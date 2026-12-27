//! Shared framing for sign-in, authorization and reference pages.

use leptos::prelude::*;

use crate::ui;

pub(crate) const CONTENT: &str =
    "mx-auto w-full min-w-0 max-w-5xl space-y-6 px-4 py-6 sm:px-6 sm:py-10";

pub(crate) fn access(heading: impl Into<String>, content: impl IntoView) -> impl IntoView {
    let heading = heading.into();
    view! {
        <main class="grid min-h-dvh place-items-center px-4 py-10">
            <div class="w-full min-w-0 max-w-sm overflow-hidden rounded-xl border border-border bg-card shadow-sm">
                <div class="flex items-center gap-2.5 px-5 py-5 text-base font-semibold tracking-tight sm:px-7">
                    {ui::mark()} "MonaDao"
                </div>
                <div class="relative border-t border-dashed border-border" aria-hidden="true">
                    <span class="absolute -top-2 -left-2 size-4 rounded-full border border-border bg-background"></span>
                    <span class="absolute -top-2 -right-2 size-4 rounded-full border border-border bg-background"></span>
                </div>
                <div class="space-y-5 px-5 py-6 sm:px-7 sm:py-7 [&_.btn]:w-full">
                    <h1 class=ui::H1>{heading}</h1>
                    {content}
                </div>
            </div>
        </main>
    }
}
