//! Local Leptos primitives. Only semantic variants and native HTML cross this boundary.

use leptos::prelude::*;

mod controls;
pub(crate) use controls::{
    BUTTON, INPUT, Variant, action, check, field, labelled_action, labelled_select, link,
    named_submit, select, submit,
};

pub(crate) const CONTAINER: &str = "mx-auto w-full max-w-7xl px-4 sm:px-6 lg:px-8";
pub(crate) const SECTION: &str = "min-w-0 scroll-mt-5 space-y-4 rounded-xl border border-border bg-card p-4 text-card-foreground sm:p-6";
pub(crate) const FORM: &str = "flex min-w-0 flex-wrap items-end gap-3";
pub(crate) const TABLE: &str = "table w-full [&_td]:whitespace-normal [&_td]:wrap-anywhere";
pub(crate) const H1: &str = "text-2xl font-semibold tracking-tight text-foreground";
pub(crate) const H2: &str = "text-lg font-semibold tracking-tight text-foreground";
pub(crate) const H3: &str = "text-base font-semibold text-foreground";
pub(crate) const HELP: &str = "text-sm leading-relaxed text-muted-foreground";
pub(crate) const SUMMARY: &str = "cursor-pointer rounded-md py-2 text-sm font-medium marker:text-muted-foreground hover:text-primary";

pub(crate) const TICKET_PATH: &str =
    "M3 5h18v5a2 2 0 0 0 0 4v5H3v-5a2 2 0 0 0 0-4z M14 5v2m0 4v2m0 4v2";

pub(crate) fn mark() -> impl IntoView {
    view! {
        <span aria-hidden="true" class="grid size-8 shrink-0 place-items-center rounded-lg bg-primary text-primary-foreground">
            <svg class="size-6 -rotate-12" viewBox="0 0 24 24" fill="none"
                stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                <path d=TICKET_PATH/>
            </svg>
        </span>
    }
}

pub(crate) fn alert(message: impl Into<String>) -> impl IntoView {
    let message = message.into();
    view! {
        <div role="alert" class="alert border-destructive/35" data-variant="destructive">{message}</div>
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Neutral,
    Success,
    Warning,
    Info,
    Pending,
    Danger,
}

impl Tone {
    fn class(self) -> &'static str {
        match self {
            Self::Neutral => "badge bg-status-closed text-status-closed-fg",
            Self::Success => "badge bg-status-active text-status-active-fg",
            Self::Warning => "badge bg-status-review text-status-review-fg",
            Self::Info => "badge bg-status-open text-status-open-fg",
            Self::Pending => "badge bg-status-issue text-status-issue-fg",
            Self::Danger => "badge bg-status-rejected text-status-rejected-fg",
        }
    }
}

pub(crate) fn badge(label: &'static str, tone: Tone) -> impl IntoView {
    status_badge(label, tone, None)
}

pub(crate) fn status_badge(
    label: &'static str,
    tone: Tone,
    status: Option<&'static str>,
) -> impl IntoView {
    view! {
        <span class=tone.class() data-variant="ghost" data-status=status>{label}</span>
    }
}
