//! Single-process integration host. Only for isolated trials behind a trusted HTTPS proxy.
//! No session, credential or event content is written to stdout or stderr.

mod github;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, value::RawValue};
use ticket_application::{Error, OrgId, Organization, QueueId};
use ticket_auth::Secret;
use ticket_connectors::{
    bots::BotWorker,
    github::{GithubApp, GithubConfig},
};
use ticket_web::{Organizations, workspace};
use tokio::{net::TcpListener, task::JoinSet};
use trillium::{Handler, HttpConfig, state};
use trillium_router::Router;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    origin: String,
    listen: SocketAddr,
    organizations: Vec<Tenant>,
    github: Option<GithubConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tenant {
    id: u64,
    queues: Vec<u64>,
    #[serde(default)]
    bots: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(tag = "platform", rename_all = "lowercase", deny_unknown_fields)]
enum BotCredentialFiles {
    Wecom {
        bot_id_file: PathBuf,
        secret_file: PathBuf,
    },
}

fn install_bot(org: &mut Organization, raw: &RawValue) -> Result<BotWorker, Error> {
    if let Ok(BotCredentialFiles::Wecom {
        bot_id_file,
        secret_file,
    }) = serde_json::from_str(raw.get())
    {
        let bot_id = read_private_text(&bot_id_file)?;
        let secret = read_private_text(&secret_file)?;
        let config = json!({
            "platform":"wecom",
            "bot_id":bot_id,
            "secret":secret
        });
        let bytes = serde_json::to_vec(&config).map_err(|_| Error::Invalid)?;
        return BotWorker::install(org, &bytes);
    }
    BotWorker::install(org, raw.get().as_bytes())
}

struct Server {
    listen: SocketAddr,
    registry: Organizations,
    workers: Vec<(OrgId, BotWorker)>,
    sessions: BTreeMap<OrgId, Secret>,
    github: Option<github::Github>,
}

impl Server {
    fn configure(bytes: &[u8]) -> Result<Self, Error> {
        let config: Config = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if !config.listen.ip().is_loopback()
            || config.listen.port() == 0
            || config.organizations.is_empty()
        {
            return Err(Error::Invalid);
        }
        let github = config.github.map(GithubApp::new).transpose()?;
        let mut workers = Vec::new();
        let mut sessions = BTreeMap::new();
        let mut orgs = Vec::new();
        let mut streams = BTreeSet::new();
        for tenant in config.organizations {
            let id = OrgId(tenant.id);
            let queues = tenant.queues.into_iter().map(QueueId).collect::<Vec<_>>();
            let (mut org, cookie) = Organization::provision(id, &queues)?;
            if github.is_some() {
                org.enable_github();
            }
            if sessions.insert(id, cookie).is_some() {
                return Err(Error::Conflict);
            }
            for bot in tenant.bots {
                let worker = install_bot(&mut org, &bot)?;
                let (platform, key) = worker.stream_key();
                if !streams.insert((platform.name(), key.to_owned())) {
                    return Err(Error::Conflict);
                }
                workers.push((id, worker));
            }
            orgs.push(org);
        }
        let registry = Organizations::new(&config.origin, orgs)?;
        let github = github.map(|app| github::Github::new(app, registry.clone()));
        Ok(Self {
            listen: config.listen,
            registry,
            github,
            workers,
            sessions,
        })
    }

    fn handoff(&mut self, path: &Path) -> std::io::Result<()> {
        // Require a fresh directory in a trusted private parent. Never overwrite a session.
        DirBuilder::new().mode(0o700).create(path)?;
        for (org, cookie) in std::mem::take(&mut self.sessions) {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path.join(format!("{}.admin-session", org.0)))?;
            file.write_all(cookie.expose().as_bytes())?;
        }
        Ok(())
    }

    fn http_app(&self) -> impl Handler + use<> {
        let mut routes = Router::new();
        if self.github.is_some() {
            routes = github::Github::routes(routes);
        }
        (
            self.github.clone().map(state),
            workspace(self.registry.clone(), routes),
        )
    }

    async fn serve(mut self, sessions: &Path) -> Result<(), Error> {
        let listener = TcpListener::bind(self.listen)
            .await
            .map_err(|_| Error::Unavailable)?;
        let orgs = self.sessions.keys().copied().collect::<Vec<_>>();
        self.handoff(sessions).map_err(|_| Error::Unavailable)?;
        let http = self.http_app();
        let mut tasks = JoinSet::new();
        for (id, worker) in self.workers {
            let state = self.registry.clone();
            tasks.spawn(async move { worker.serve(state.tenant(id)?).await });
        }
        if let Some(github) = self.github {
            for org in orgs {
                let worker = github.clone();
                tasks.spawn(async move { worker.serve(org).await });
            }
        }
        let server = trillium_tokio::config()
            .with_prebound_server(listener)
            .with_http_config(
                HttpConfig::default().with_received_body_max_len(github::OAUTH_FORM_LIMIT),
            );
        tokio::select! {
            ()=server.run_async(http)=>Ok(()),
            exited=tasks.join_next(), if !tasks.is_empty()=>{
                match exited {
                    Some(Ok(Err(error)))=>Err(error),
                    _=>Err(Error::Unavailable),
                }
            }
        }
    }
}

fn read_private_file(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let file = File::open(path).map_err(|_| Error::Unavailable)?;
    let metadata = file.metadata().map_err(|_| Error::Unavailable)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(Error::Forbidden);
    }
    let mut bytes = Vec::new();
    file.take(limit.checked_add(1).ok_or(Error::Invalid)?)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    if u64::try_from(bytes.len()).map_err(|_| Error::Invalid)? > limit {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

fn read_private_text(path: &Path) -> Result<String, Error> {
    let bytes = read_private_file(path, 4096)?;
    let value = String::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    Ok(value.trim_end_matches(['\r', '\n']).to_owned())
}

fn load(path: &Path) -> Result<Server, Error> {
    Server::configure(&read_private_file(path, 1_048_576)?)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let config = env::var_os("TICKET_SERVER_CONFIG").ok_or(Error::Invalid)?;
    let sessions = env::var_os("TICKET_SESSION_DIR").ok_or(Error::Invalid)?;
    load(Path::new(&config))?.serve(Path::new(&sessions)).await
}

#[cfg(test)]
mod tests;
