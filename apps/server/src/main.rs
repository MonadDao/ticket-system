//! Single-process integration host. Only for isolated trials behind a trusted HTTPS proxy.
//! No session, credential or event content is written to stdout or stderr.

mod github;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use serde::Deserialize;
use serde_json::value::RawValue;
use ticket_application::{Error, OrgId, Organization, QueueId};
use ticket_auth::Secret;
use ticket_connectors::{
    bots::BotWorker,
    github::{GithubApp, GithubConfig},
};
use ticket_web::{Organizations, integration_router};
use tokio::{net::TcpListener, task::JoinSet};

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
                let worker = BotWorker::install(&mut org, bot.get().as_bytes())?;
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

    async fn serve(mut self, sessions: &Path) -> Result<(), Error> {
        let listener = TcpListener::bind(self.listen)
            .await
            .map_err(|_| Error::Unavailable)?;
        let orgs = self.sessions.keys().copied().collect::<Vec<_>>();
        self.handoff(sessions).map_err(|_| Error::Unavailable)?;
        let mut tasks = JoinSet::new();
        for (id, worker) in self.workers {
            let state = self.registry.clone();
            tasks.spawn(async move { worker.serve(state.tenant(id)?).await });
        }
        let mut router = integration_router(self.registry);
        if let Some(github) = self.github {
            router = router.merge(github.router());
            for org in orgs {
                let worker = github.clone();
                tasks.spawn(async move { worker.serve(org).await });
            }
        }
        tokio::select! {
            result=axum::serve(listener,router)=>result.map_err(|_|Error::Unavailable),
            exited=tasks.join_next(), if !tasks.is_empty()=>{
                match exited {
                    Some(Ok(Err(error)))=>Err(error),
                    _=>Err(Error::Unavailable),
                }
            }
        }
    }
}

fn load(path: &Path) -> Result<Server, Error> {
    let file = File::open(path).map_err(|_| Error::Unavailable)?;
    let metadata = file.metadata().map_err(|_| Error::Unavailable)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(Error::Forbidden);
    }
    let mut bytes = Vec::new();
    file.take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    if bytes.len() > 1_048_576 {
        return Err(Error::Invalid);
    }
    Server::configure(&bytes)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let config = env::var_os("TICKET_SERVER_CONFIG").ok_or(Error::Invalid)?;
    let sessions = env::var_os("TICKET_SESSION_DIR").ok_or(Error::Invalid)?;
    load(Path::new(&config))?.serve(Path::new(&sessions)).await
}

#[cfg(test)]
mod tests;
