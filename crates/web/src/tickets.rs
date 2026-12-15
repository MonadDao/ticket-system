use leptos::prelude::*;

pub use ticket_application::Status;

/// Renders a status as readable text with matching semantic colors.
#[component]
pub fn TicketStatusBadge(
    /// Status already selected for display by the page model.
    status: Status,
) -> impl IntoView {
    let (label, class) = match status {
        Status::Open => ("待处理", "bg-status-open text-status-open-fg"),
        Status::PendingReview => ("待审查", "bg-status-open text-status-open-fg"),
        Status::Rejected => ("已驳回", "bg-status-closed text-status-closed-fg"),
        Status::AwaitingIssue => ("待关联 GitHub Issue", "bg-status-open text-status-open-fg"),
        Status::InProgress => ("执行中", "bg-status-open text-status-open-fg"),
        Status::Closed => ("已关闭", "bg-status-closed text-status-closed-fg"),
    };
    view! { <span class=class data-status=status_name(status)>{label}</span> }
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
        <header>
            <h1>{title}</h1>
            <TicketStatusBadge status=status/>
        </header>
    }
}
