//! Single-process integration host. Only for isolated trials behind a trusted HTTPS proxy.
//! No session, credential or event content is written to stdout or stderr.

mod github;
mod platform;
mod workspace;

use workspace::Workspace;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, value::RawValue};
use ticket_application::{
    DeepSeekKey, Error, ModelName, OrgId, Organization, OrganizationProfile, QueueId,
};
use ticket_auth::{PasswordHashError, Secret, hash_platform_password};
use ticket_connectors::{
    bots::BotWorker,
    github::{GithubApp, GithubConfig},
};
use ticket_postgres::{PostgresModels, PostgresPlatformAuth, StoredModelSettings};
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
    #[serde(default)]
    trial_org_handoff: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tenant {
    id: u64,
    name: Option<String>,
    queues: Vec<u64>,
    models: Option<Vec<String>>,
    model: Option<String>,
    deepseek_api_key_file: Option<PathBuf>,
    #[serde(default)]
    bots: Vec<Box<RawValue>>,
    #[serde(default)]
    auto_start_bots: bool,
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
    platform: Option<platform::Platform>,
}

impl Server {
    #[cfg(test)]
    async fn configure(bytes: &[u8], store: Option<Arc<PostgresModels>>) -> Result<Self, Error> {
        Self::configure_with_workspace(bytes, store, None).await
    }

    async fn configure_with_workspace(
        bytes: &[u8],
        store: Option<Arc<PostgresModels>>,
        workspace: Option<Arc<Workspace>>,
    ) -> Result<Self, Error> {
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
            let models = tenant
                .models
                .map(|names| {
                    let mut models = names
                        .iter()
                        .map(|name| ModelName::try_from(name.as_str()))
                        .collect::<Result<Vec<_>, _>>()?;
                    models.sort_unstable();
                    models.dedup();
                    Ok::<_, Error>(models)
                })
                .transpose()?;
            let has_remote_model =
                |models: &[ModelName]| models.iter().any(|model| model.deepseek_id().is_some());
            let remote_seed = models.as_deref().is_some_and(has_remote_model);
            if (!remote_seed && tenant.deepseek_api_key_file.is_some())
                || (remote_seed
                    && store
                        .as_ref()
                        .map_or(tenant.deepseek_api_key_file.is_none(), |db| {
                            !db.supports_deepseek()
                        }))
            {
                return Err(Error::Invalid);
            }
            let key = tenant
                .deepseek_api_key_file
                .as_deref()
                .map(read_private_text)
                .transpose()?
                .map(DeepSeekKey::try_from)
                .transpose()?;
            let model = tenant
                .model
                .as_deref()
                .map(ModelName::try_from)
                .transpose()?;
            if model.as_ref().is_some_and(|model| {
                models
                    .as_ref()
                    .is_none_or(|catalog| !catalog.contains(model))
            }) {
                return Err(Error::Forbidden);
            }
            let StoredModelSettings {
                catalog,
                model,
                deepseek_key,
            } = match &store {
                Some(store) => {
                    store
                        .restore(id, models.as_deref(), model.as_ref(), key.as_ref())
                        .await?
                }
                None => StoredModelSettings {
                    catalog: models.unwrap_or_default(),
                    model,
                    deepseek_key: key,
                },
            };
            if store.as_ref().is_some_and(|db| !db.supports_deepseek())
                && has_remote_model(&catalog)
            {
                return Err(Error::Invalid);
            }
            let profile = OrganizationProfile::new(tenant.name.as_deref(), catalog, model)?
                .with_deepseek_key(deepseek_key);
            let (mut org, cookie) = Organization::provision_with_profile(id, &queues, profile)?;
            if github.is_some() {
                org.enable_github();
            }
            for bot in tenant.bots {
                let worker = install_bot(&mut org, &bot)?;
                let (platform, key) = worker.stream_key();
                if !streams.insert((platform.name(), key.to_owned())) {
                    return Err(Error::Conflict);
                }
                workers.push((id, worker));
            }
            if tenant.auto_start_bots {
                let mut admin = org.admin(cookie.expose())?;
                let deployments: Vec<_> = admin
                    .deployments()
                    .map(|app| (app.id(), app.revision()))
                    .collect();
                for (deployment, revision) in deployments {
                    admin.set_deployment(deployment, revision, true)?;
                }
            }
            if let Some(storage) = &workspace {
                org.attach_workspace(storage.clone())?;
            }
            if sessions.insert(id, cookie).is_some() {
                return Err(Error::Conflict);
            }
            orgs.push(org);
        }
        let mut registry = Organizations::new(&config.origin, orgs)?;
        if config.trial_org_handoff {
            registry = registry.with_trial_handoff()?;
        }
        if let Some(store) = store {
            let runtime = tokio::runtime::Handle::try_current().map_err(|_| Error::Unavailable)?;
            registry = registry.with_model_store(store, runtime);
        }
        let github = github.map(|app| github::Github::new(app, registry.clone()));
        Ok(Self {
            listen: config.listen,
            registry,
            github,
            platform: None,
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
        if self.platform.is_some() {
            routes = platform::Platform::routes(routes);
        }
        (
            self.github.clone().map(state),
            self.platform.clone().map(state),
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

async fn model_store() -> Result<Option<Arc<PostgresModels>>, Error> {
    let Some(path) = env::var_os("TICKET_MODEL_DATABASE_URL_FILE") else {
        return Ok(None);
    };
    let dsn = read_private_text(Path::new(&path))?;
    let key = env::var_os("TICKET_MODEL_KEY_FILE")
        .map(|file| {
            read_private_file(Path::new(&file), 32)?
                .try_into()
                .map_err(|_| Error::Invalid)
        })
        .transpose()?;
    Ok(Some(Arc::new(
        PostgresModels::connect(&dsn, key.as_ref()).await?,
    )))
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<(), Error> {
    let mut args = env::args_os().skip(1);
    let sessions = match (args.next(), args.next()) {
        (None, None) => Some(env::var_os("TICKET_SESSION_DIR").ok_or(Error::Invalid)?),
        (Some(flag), None) if flag == "--seed-model-settings" => None,
        (Some(flag), None) if flag == "--hash-platform-admin-password" => {
            let path = env::var_os("TICKET_PLATFORM_ADMIN_PASSWORD_FILE").ok_or(Error::Invalid)?;
            let password = read_private_text(Path::new(&path))?;
            let hash = hash_platform_password(&password).map_err(|err| match err {
                PasswordHashError::InvalidLength => Error::Invalid,
                PasswordHashError::Unavailable => Error::Unavailable,
            })?;
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{hash}").map_err(|_| Error::Unavailable)?;
            stdout.flush().map_err(|_| Error::Unavailable)?;
            return Ok(());
        }
        _ => return Err(Error::Invalid),
    };
    let config = env::var_os("TICKET_SERVER_CONFIG").ok_or(Error::Invalid)?;
    let bytes = read_private_file(Path::new(&config), 1_048_576)?;
    let store = model_store().await?;
    if sessions.is_none() && store.is_none() {
        return Err(Error::Invalid);
    }
    // Only the one-shot model seed is allowed to run without ticket storage.
    let workspace = sessions
        .as_ref()
        .map(|_| {
            let path = env::var_os("TICKET_WORKSPACE_DATABASE_URL_FILE").ok_or(Error::Invalid)?;
            Workspace::connect(&read_private_text(Path::new(&path))?)
        })
        .transpose()?;
    let mut server = Server::configure_with_workspace(&bytes, store, workspace).await?;
    if let Some(sessions) = sessions {
        if let Some(path) = env::var_os("TICKET_PLATFORM_DATABASE_URL_FILE") {
            let dsn = read_private_text(Path::new(&path))?;
            let store = PostgresPlatformAuth::connect(&dsn).await?;
            server.platform = Some(platform::Platform::new(store, server.registry.clone())?);
        }
        server.serve(Path::new(&sessions)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
