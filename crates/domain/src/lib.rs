//! Pure ticket rules. Membership and queue authorization belong to the calling use case.

mod tickets;

pub use tickets::{
    CloseError, InvalidTicketVersion, ProjectAction, Status, TicketState, TicketVersion,
};
