//! Opt-in, tenant-pinned platform transports. A worker is created per application,
//! never per group. It remains offline until an administrator requests deployment.
mod gateway;
mod protocol;
mod session;

use std::sync::Mutex;
use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;
use ticket_application::{
    DeploymentId, DeploymentRun, Error, LinkState, OrgId, Organization, Platform,
};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::{connect_async_with_config, tungstenite::protocol::WebSocketConfig};

use crate::{Connection, Installation, require};

#[derive(Deserialize)]
#[serde(tag = "platform", deny_unknown_fields)]
enum Credentials {
    #[serde(rename = "wecom")]
    WeCom { bot_id: String, secret: String },
    #[serde(rename = "feishu")]
    Feishu {
        tenant_key: String,
        app_id: String,
        app_secret: String,
        bot_open_id: String,
    },
    #[serde(rename = "dingtalk")]
    DingTalk {
        corp_id: String,
        robot_code: String,
        client_id: String,
        client_secret: String,
    },
}

impl Credentials {
    fn connection(&self) -> Connection<'_> {
        match self {
            Self::WeCom { bot_id, .. } => Connection::WeComMentions { bot_id },
            Self::Feishu {
                tenant_key,
                app_id,
                bot_open_id,
                ..
            } => Connection::Feishu {
                tenant: tenant_key,
                app_id,
                bot_open_id,
            },
            Self::DingTalk {
                corp_id,
                robot_code,
                ..
            } => Connection::DingTalk {
                corp_id,
                robot_code,
            },
        }
    }

    fn validate(&self) -> Result<(), Error> {
        let identifier = |value: &str| {
            !value.is_empty()
                && value.len() <= 256
                && !value.contains(['/', ':', '?', '#', '&', '<', '>'])
                && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        };
        let (ids_valid, secret) = match self {
            Self::WeCom { bot_id, secret } => (identifier(bot_id), secret),
            Self::Feishu {
                tenant_key,
                app_id,
                app_secret,
                bot_open_id,
            } => (
                identifier(tenant_key) && identifier(app_id) && identifier(bot_open_id),
                app_secret,
            ),
            Self::DingTalk {
                corp_id,
                robot_code,
                client_id,
                client_secret,
            } => (
                identifier(corp_id) && identifier(robot_code) && identifier(client_id),
                client_secret,
            ),
        };
        if !ids_valid
            || secret.is_empty()
            || secret.len() > 4096
            || secret.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// Worker state stays outside of the HTTP registry. No credential is exposed to
/// the admin view, API, audit trail or error messages.
pub struct BotWorker {
    org: OrgId,
    id: DeploymentId,
    credentials: Credentials,
    http: Client,
}

impl BotWorker {
    /// Bind one host-provided credential to its tenant. Use a secret store or
    /// private mount, never untrusted request data. There is no network I/O here.
    ///
    /// # Errors
    /// Invalid, duplicate or unsupported configuration fails closed.
    pub fn install(org: &mut Organization, config: &[u8]) -> Result<Self, Error> {
        if config.len() > 8192 {
            return Err(Error::Invalid);
        }
        let credentials: Credentials =
            serde_json::from_slice(config).map_err(|_| Error::Invalid)?;
        credentials.validate()?;
        let http = gateway::client()?;
        let (platform, app) = Installation::new(org.id(), credentials.connection()).identity();
        let id = org.register_deployment(platform, &app)?;
        Ok(Self {
            org: org.id(),
            id,
            credentials,
            http,
        })
    }

    /// Non-secret platform key used to prevent a second worker consuming the same stream.
    #[must_use]
    pub fn stream_key(&self) -> (Platform, &str) {
        match &self.credentials {
            Credentials::WeCom { bot_id, .. } => (Platform::WeCom, bot_id),
            Credentials::Feishu { app_id, .. } => (Platform::Feishu, app_id),
            Credentials::DingTalk { client_id, .. } => (Platform::DingTalk, client_id),
        }
    }

    fn current(&self, tenant: &Mutex<Organization>) -> Result<Option<DeploymentRun>, Error> {
        let org = tenant.lock().map_err(|_| Error::Unavailable)?;
        require(org.id() == self.org)?;
        let deployment = org.deployment(self.id)?;
        let (platform, app) = Installation::new(self.org, self.credentials.connection()).identity();
        require(deployment.platform() == platform && deployment.app() == app)?;
        Ok(deployment.run())
    }

    /// Run only this tenant's requested generation, reconnecting after bounded
    /// backoff. Drop the future to shut down, including in-flight I/O.
    ///
    /// # Errors
    /// A foreign, missing or poisoned tenant terminates the worker.
    pub async fn serve(self, tenant: &Mutex<Organization>) -> Result<(), Error> {
        let mut delay = 1;
        loop {
            let Some(run) = self.current(tenant)? else {
                sleep(Duration::from_secs(1)).await;
                delay = 1;
                continue;
            };
            let live = Live {
                run,
                tenant,
                installation: Installation::new(self.org, self.credentials.connection()),
            };
            let started = Instant::now();
            tokio::select! {
                outcome=self.connect(&live)=>{
                    if outcome.is_ok() {return Ok(());}
                    match live.report(LinkState::Retrying) {
                        Ok(()) => {},
                        Err(Error::Forbidden) => {delay=1; continue;}
                        Err(e) => return Err(e),
                    }
                },
                stopped=live.stopped()=>{stopped?;delay=1;continue;}
            }
            if started.elapsed() > Duration::from_secs(120) {
                delay = 1;
            }
            tokio::select! {
                ()=sleep(Duration::from_secs(delay))=>delay=(delay*2).min(60),
                stopped=live.stopped()=>{stopped?;delay=1;}
            }
        }
    }

    async fn connect(&self, live: &Live<'_>) -> Result<(), Error> {
        live.report(LinkState::Connecting)?;
        let endpoint = gateway::open(&self.http, &self.credentials).await?;
        let limits = WebSocketConfig::default()
            .max_message_size(Some(protocol::LIMIT))
            .max_frame_size(Some(protocol::LIMIT));
        let (mut socket, _) = timeout(
            Duration::from_secs(10),
            connect_async_with_config(endpoint.url.as_str(), Some(limits), true),
        )
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)?;
        if let Credentials::WeCom { bot_id, secret } = &self.credentials {
            live.check()?;
            timeout(
                Duration::from_secs(8),
                session::subscribe(&mut socket, bot_id, secret),
            )
            .await
            .map_err(|_| Error::Unavailable)??;
        }
        session::serve(self, live, &mut socket, &endpoint).await
    }
}

struct Live<'a> {
    tenant: &'a Mutex<Organization>,
    run: DeploymentRun,
    installation: Installation<'a>,
}

impl Live<'_> {
    fn with_org<T>(
        &self,
        action: impl FnOnce(&mut Organization) -> Result<T, Error>,
    ) -> Result<T, Error> {
        Organization::transact(self.tenant, |org| {
            self.run.check(org)?;
            action(org)
        })
    }

    fn check(&self) -> Result<(), Error> {
        // Local connection liveness is polled every 250 ms. Authorization
        // for messages and deliveries is checked separately in with_org.
        let org = self.tenant.lock().map_err(|_| Error::Unavailable)?;
        self.run.check(&org)
    }
    fn report(&self, state: LinkState) -> Result<(), Error> {
        self.with_org(|org| self.run.report(org, state))
    }

    async fn stopped(&self) -> Result<(), Error> {
        loop {
            sleep(Duration::from_millis(250)).await;
            match self.check() {
                Ok(()) => {}
                Err(Error::Forbidden) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }
}
