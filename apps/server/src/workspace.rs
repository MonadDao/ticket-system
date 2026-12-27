//! Bridge synchronous web and worker operations to a separately driven SQLx
//! runtime. Client disconnects cannot cancel a submitted database write.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use ticket_application::{Audit, Error, OrgId, WorkspaceData, WorkspaceStore};
use ticket_postgres::PostgresWorkspace;
use tokio::runtime::{Builder, Handle};
use tokio::sync::oneshot;

pub(super) struct Workspace {
    database: Arc<PostgresWorkspace>,
    runtime: Handle,
    // The driver finishes when the last tenant drops the store.
    _shutdown: oneshot::Sender<()>,
}

impl Workspace {
    pub(super) fn connect(dsn: &str) -> Result<Arc<Self>, Error> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Unavailable)?;
        let handle = runtime.handle().clone();
        let (shutdown, stopped) = oneshot::channel();
        let dsn = dsn.to_owned();
        let (ready, connected) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("ticket-postgres".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let database = PostgresWorkspace::connect(&dsn).await;
                    if ready.send(database).is_ok() {
                        let _closed = stopped.await;
                    }
                });
            })
            .map_err(|_| Error::Unavailable)?;
        let database = connected.recv().map_err(|_| Error::Unavailable)??;
        Ok(Arc::new(Self {
            database: Arc::new(database),
            runtime: handle,
            _shutdown: shutdown,
        }))
    }

    fn run<T: Send + 'static>(
        &self,
        operation: impl Future<Output = Result<T, Error>> + Send + 'static,
    ) -> Result<T, Error> {
        let (send, receive) = mpsc::sync_channel(1);
        let _task = self.runtime.spawn(async move {
            let _delivered = send.send(operation.await);
        });
        receive
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| Error::Unavailable)?
    }
}

impl WorkspaceStore for Workspace {
    fn load(&self, org: OrgId) -> Result<Option<(i64, WorkspaceData)>, Error> {
        let db = Arc::clone(&self.database);
        self.run(async move { db.load(org).await })
    }

    fn check_revision(&self, org: OrgId, revision: i64) -> Result<(), Error> {
        let db = Arc::clone(&self.database);
        self.run(async move { db.check_revision(org, revision).await })
    }

    fn save(
        &self,
        org: OrgId,
        revision: i64,
        data: WorkspaceData,
        audit: Vec<Audit>,
    ) -> Result<i64, Error> {
        let db = Arc::clone(&self.database);
        self.run(async move { db.save(org, revision, &data, &audit).await })
    }
}
