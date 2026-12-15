use leptos::prelude::*;

/// Display values from an already authorized page model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// Awaiting resolution.
    Open,
    /// Work is complete.
    Closed,
}

/// Renders a status as readable text with matching semantic colors.
#[component]
pub fn TicketStatusBadge(
    /// Status already selected for display by the page model.
    status: Status,
) -> impl IntoView {
    let (label, class) = match status {
        Status::Open => ("待处理", "bg-status-open text-status-open-fg"),
        Status::Closed => ("已关闭", "bg-status-closed text-status-closed-fg"),
    };
    view! { <span class=class>{label}</span> }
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
