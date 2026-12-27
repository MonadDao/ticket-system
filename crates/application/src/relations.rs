//! Direct ticket links within a single organization.

use std::collections::BTreeSet;

use crate::{Actor, Admin, Audit, Error, MemberId, Organization, Status, TicketId};

/// Change requested by an organization administrator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelationAction {
    /// Show the two tickets in each other's related work.
    Link,
    /// Remove only the direct link between these tickets.
    Unlink,
}

/// A visible neighbor on the board, with its own current project and workflow.
pub struct RelatedTicket {
    /// Organization-local number.
    pub id: TicketId,
    /// Untrusted title for plain-text rendering.
    pub title: String,
    /// Project name, or absent for an unclassified ticket.
    pub project: Option<String>,
    /// Current stage of the related ticket.
    pub status: Status,
}

#[derive(Default)]
pub(super) struct Relations {
    pub(super) revision: u64,
    pub(super) ids: BTreeSet<TicketId>,
}

impl Organization {
    pub(super) fn related_tickets(
        &self,
        id: TicketId,
        viewer: Option<MemberId>,
    ) -> Vec<RelatedTicket> {
        let Some(links) = self.relations.get(&id) else {
            return Vec::new();
        };
        links
            .ids
            .iter()
            .rev()
            .filter_map(|&other| {
                let ticket = self.tickets.get(&other)?;
                if viewer.is_some_and(|member| !self.can_read(other, member, ticket.queue)) {
                    return None;
                }
                Some(RelatedTicket {
                    id: other,
                    title: ticket.title.clone(),
                    project: ticket
                        .project
                        .and_then(|key| self.projects.get(&key))
                        .map(|project| project.name.clone()),
                    status: ticket.state.status(),
                })
            })
            .collect()
    }
}

impl Admin<'_> {
    /// Revision of this ticket's direct links, independent of workflow changes.
    ///
    /// # Errors
    /// Returns not found for a ticket outside this organization.
    pub fn relation_revision(&self, id: TicketId) -> Result<u64, Error> {
        if !self.0.tickets.contains_key(&id) {
            return Err(Error::NotFound);
        }
        Ok(self.0.relations.get(&id).map_or(0, |links| links.revision))
    }

    /// Update both ends under one organization lock and audit the pair once.
    /// Repeating the current state is a no-op, including from the opposite end.
    ///
    /// ```
    /// use ticket_application::{OrgId, Organization, QueueId, RelationAction};
    /// let (mut org, cookie) = Organization::provision(OrgId(1), &[QueueId(1)])?;
    /// let mut admin = org.admin(cookie.expose())?;
    /// let mut queue = admin.access(QueueId(1))?;
    /// let a = queue.create_ticket("Export endpoint")?;
    /// let b = queue.create_ticket("Export page")?;
    /// let revision = admin.relation_revision(a)?;
    /// admin.change_relation(a, b, revision, RelationAction::Link)?;
    /// # Ok::<(), ticket_application::Error>(())
    /// ```
    ///
    /// ```compile_fail,E0599
    /// use ticket_application::{Access, RelationAction, TicketId};
    /// fn link_with_queue_grant(api: &mut Access<'_>) {
    ///     let _result = api.change_relation(TicketId(1), TicketId(2), 0, RelationAction::Link);
    /// }
    /// ```
    ///
    /// # Errors
    /// Rejects self-links, missing tickets, stale edits and revision overflow.
    pub fn change_relation(
        &mut self,
        source: TicketId,
        other: TicketId,
        revision: u64,
        action: RelationAction,
    ) -> Result<(), Error> {
        if source == other {
            return Err(Error::Invalid);
        }
        let project = self.0.tickets.get(&source).ok_or(Error::NotFound)?.project;
        let other_revision = self.relation_revision(other)?;
        let current = self.0.relations.get(&source);
        let linked = current.is_some_and(|links| links.ids.contains(&other));
        if linked == (action == RelationAction::Link) {
            return Ok(());
        }
        if revision != current.map_or(0, |links| links.revision) {
            return Err(Error::Conflict);
        }
        // Validate both increments before mutating either index. Empty entries
        // retain the revision so an old form cannot resurrect a removed link.
        let next = revision.checked_add(1).ok_or(Error::Unavailable)?;
        let reverse = other_revision.checked_add(1).ok_or(Error::Unavailable)?;
        for (id, neighbor, version) in [(source, other, next), (other, source, reverse)] {
            let links = self.0.relations.entry(id).or_default();
            links.revision = version;
            match action {
                RelationAction::Link => links.ids.insert(neighbor),
                RelationAction::Unlink => links.ids.remove(&neighbor),
            };
        }
        self.0.audit.push(Audit {
            actor: Actor::Admin,
            action: match action {
                RelationAction::Link => "ticket.link",
                RelationAction::Unlink => "ticket.unlink",
            },
            target: source.0,
            project,
            related_ticket: Some(other),
        });
        Ok(())
    }
}
