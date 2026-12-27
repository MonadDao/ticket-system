//! A single operation owns the tenant until the durable commit is acknowledged.
//! Only a snapshot crosses the storage boundary, never a session or a mutex guard.

use std::sync::{Arc, Condvar, Mutex};

use crate::{Audit, Error, OrgId, Organization, WorkspaceData};

/// Trusted storage boundary for the synchronous organization use cases.
pub trait WorkspaceStore: Send + Sync {
    /// Load a committed generation, or None for a previously unseen tenant.
    ///
    /// # Errors
    /// Fails closed on an unavailable or inconsistent database.
    fn load(&self, org: OrgId) -> Result<Option<(i64, WorkspaceData)>, Error>;

    /// Confirm the generation before returning a read from the working set.
    ///
    /// # Errors
    /// Rejects stale readers and unavailable storage.
    fn check_revision(&self, org: OrgId, revision: i64) -> Result<(), Error>;

    /// Atomically compare the revision and commit all changes and their audit.
    /// Revision zero means the tenant must not exist yet.
    ///
    /// # Errors
    /// Rejects conflicting writers and unconfirmed commits.
    fn save(
        &self,
        org: OrgId,
        revision: i64,
        data: WorkspaceData,
        audit: Vec<Audit>,
    ) -> Result<i64, Error>;
}

pub(super) struct Persistence {
    store: Arc<dyn WorkspaceStore>,
    revision: i64,
    state: State,
}

enum State {
    Ready,
    Committing(Arc<Condvar>),
    Unconfirmed,
}

impl Organization {
    /// Restore after installing host credentials but before starting any workers.
    /// First startup and interrupted Issue recovery are committed here.
    ///
    /// # Errors
    /// Rejects incompatible persisted data, repeated attachment and storage failures.
    pub fn attach_workspace(&mut self, store: Arc<dyn WorkspaceStore>) -> Result<(), Error> {
        if self.persistence.is_some() {
            return Err(Error::Conflict);
        }
        let mut revision = match store.load(self.id)? {
            None => 0,
            Some((revision, data)) => {
                self.restore_workspace(&data)?;
                revision
            }
        };
        if revision == 0 || !self.audit.is_empty() {
            revision = store.save(
                self.id,
                revision,
                self.workspace_data()?,
                self.audit.clone(),
            )?;
        }
        self.persistence = Some(Persistence {
            store,
            revision,
            state: State::Ready,
        });
        Ok(())
    }

    /// Execute one authorized operation and confirm storage before exposing the result.
    /// The host must not perform network I/O inside the operation.
    ///
    /// # Errors
    /// Propagates authorization and use-case errors. An unconfirmed mutation
    /// quarantines the working set until the host restores it from PostgreSQL.
    pub fn transact<T>(
        tenant: &Mutex<Self>,
        action: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut org = tenant.lock().map_err(|_| Error::Unavailable)?;
        let (store, revision) = loop {
            let Some(db) = &org.persistence else {
                return action(&mut org);
            };
            match &db.state {
                State::Ready => break (Arc::clone(&db.store), db.revision),
                State::Unconfirmed => return Err(Error::Unavailable),
                State::Committing(wait) => {
                    org = Arc::clone(wait).wait(org).map_err(|_| Error::Unavailable)?;
                }
            }
        };
        let id = org.id;
        let start = org.audit.len();
        let before = org.delivery_counts();
        let result = action(&mut org);
        // All business mutations append an audit. Successful read receipts and
        // acknowledged outbox entries also change without a business event.
        if org.audit.len() == start && before == org.delivery_counts() {
            drop(org);
            let value = result?;
            store.check_revision(id, revision)?;
            return Ok(value);
        }
        org.persistence.as_mut().ok_or(Error::Unavailable)?.state = State::Unconfirmed;
        let value = result?;
        let data = org.workspace_data()?;
        let audit = org.audit[start..].to_vec();
        let wait = Arc::new(Condvar::new());
        org.persistence.as_mut().ok_or(Error::Unavailable)?.state =
            State::Committing(Arc::clone(&wait));
        drop(org);
        let saved = store.save(id, revision, data, audit);
        let mut org = tenant.lock().map_err(|_| Error::Unavailable)?;
        let db = org.persistence.as_mut().ok_or(Error::Unavailable)?;
        db.state = State::Unconfirmed;
        wait.notify_all();
        db.revision = saved?;
        db.state = State::Ready;
        Ok(value)
    }

    fn delivery_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.receipts.len(),
            self.api_receipts.len(),
            self.pending.len(),
            self.notices.len(),
        )
    }
}
