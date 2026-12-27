//! Server-rendered ticket components and the organization integration router.

mod admin;
mod api;
mod board;
mod deployments;
mod github;
mod handoff;
mod integrations;
mod layouts;
mod openapi;
mod page;
mod platform;
mod projects;
mod relations;
mod ui;

pub use admin::session_cookie;
pub use github::{github_connect, github_selection};
pub use integrations::{Organizations, workspace};
pub use platform::{platform_directory, platform_login};

pub mod http;

/// Ticket views for authorized page models.
pub mod tickets;
