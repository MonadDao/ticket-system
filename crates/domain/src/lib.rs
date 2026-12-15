//! Pure ticket rules. Membership and queue authorization belong to the calling use case.

mod tickets;

pub use tickets::{CloseError, InvalidTicketVersion, Status, TicketState, TicketVersion};
