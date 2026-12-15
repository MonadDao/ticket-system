//! Server-rendered ticket components and the organization integration router.

mod admin;
mod api;
mod board;
mod deployments;
mod github;
mod integrations;
mod page;
mod projects;

pub use admin::session_cookie;
pub use github::{github_connect, github_selection};
pub use integrations::{Failure, Organizations, integration_router, protect};

/// Ticket views for authorized page models.
pub mod tickets;
