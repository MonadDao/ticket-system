use leptos::prelude::*;

use crate::ui::{self, Tone};

pub use ticket_application::Status;

/// Renders a status as readable text with matching semantic colors.
#[component]
pub fn TicketStatusBadge(
    /// Status already selected for display by the page model.
    status: Status,
) -> impl IntoView {
    let (label, tone) = match status {
        Status::Open => ("待处理", Tone::Info),
        Status::PendingReview => ("待审查", Tone::Warning),
        Status::Rejected => ("已驳回", Tone::Danger),
        Status::AwaitingIssue => ("待关联 GitHub Issue", Tone::Pending),
        Status::InProgress => ("执行中", Tone::Success),
        Status::Closed => ("已关闭", Tone::Neutral),
    };
    ui::status_badge(label, tone, Some(status_name(status)))
}

pub(crate) fn status_name(status: Status) -> &'static str {
    match status {
        Status::Open => "open",
        Status::PendingReview => "pending_review",
        Status::Rejected => "rejected",
        Status::AwaitingIssue => "awaiting_issue",
        Status::InProgress => "in_progress",
        Status::Closed => "closed",
    }
}

/// Renders a ticket title as escaped text alongside its [`TicketStatusBadge`].
#[component]
pub fn TicketHeading(
    /// Untrusted plain text supplied by the author.
    title: String,
    /// Current visible status.
    status: Status,
) -> impl IntoView {
    view! {
        <header class="flex flex-wrap items-center gap-3">
            <h1 class=ui::H1>{title}</h1>
            <TicketStatusBadge status=status/>
        </header>
    }
}
