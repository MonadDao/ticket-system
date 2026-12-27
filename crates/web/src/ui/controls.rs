use leptos::prelude::*;

pub(crate) const INPUT: &str = "input w-full min-w-0";
pub(crate) const BUTTON: &str = "btn max-w-full cursor-pointer whitespace-normal";

#[derive(Clone, Copy)]
pub(crate) enum Variant {
    Primary,
    Outline,
    Ghost,
    Danger,
}

impl Variant {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Outline => "outline",
            Self::Ghost => "ghost",
            Self::Danger => "destructive",
        }
    }
}

// A link navigates. Only the explicit submit helpers can submit a form.
pub(crate) fn link(href: String, label: &'static str, variant: Variant) -> impl IntoView {
    view! {
        <a href=href class=BUTTON data-variant=variant.name()>{label}</a>
    }
}

fn submit_button(
    label: &'static str,
    variant: Variant,
    field: Option<(&'static str, String)>,
    aria: Option<String>,
) -> impl IntoView {
    let (name, value) = field.unzip();
    view! {
        <button type="submit" class=BUTTON data-variant=variant.name()
            name=name value=value aria-label=aria>{label}</button>
    }
}

pub(crate) fn submit(label: &'static str, variant: Variant) -> impl IntoView {
    submit_button(label, variant, None, None)
}

pub(crate) fn named_submit(
    name: &'static str,
    value: impl ToString,
    label: &'static str,
    variant: Variant,
) -> impl IntoView {
    submit_button(label, variant, Some((name, value.to_string())), None)
}

pub(crate) fn action(value: &'static str, label: &'static str, variant: Variant) -> impl IntoView {
    named_submit("action", value, label, variant)
}

pub(crate) fn labelled_action(
    value: &'static str,
    label: &'static str,
    variant: Variant,
    aria_label: String,
) -> impl IntoView {
    submit_button(
        label,
        variant,
        Some(("action", value.into())),
        Some(aria_label),
    )
}

pub(crate) fn field(label: impl Into<String>, control: impl IntoView) -> impl IntoView {
    let label = label.into();
    view! {
        <label class="grid min-w-0 flex-1 basis-44 gap-2 text-sm font-medium">
            <span>{label}</span>
            {control}
        </label>
    }
}

pub(crate) fn check(name: &'static str, label: &'static str, checked: bool) -> impl IntoView {
    view! {
        <label class="label min-h-8 min-w-0 cursor-pointer leading-snug">
            <input class="size-4 shrink-0 cursor-pointer accent-primary" type="checkbox" name=name value="yes" checked=checked/>
            {label}
        </label>
    }
}

fn native_select(
    name: &'static str,
    options: impl IntoView,
    label: Option<&'static str>,
    required: bool,
) -> impl IntoView {
    view! {
        <select name=name class="select min-w-0 w-full cursor-pointer" aria-label=label required=required>
            {options}
        </select>
    }
}

pub(crate) fn select(name: &'static str, options: impl IntoView) -> impl IntoView {
    native_select(name, options, None, false)
}

pub(crate) fn labelled_select(
    name: &'static str,
    options: impl IntoView,
    label: &'static str,
) -> impl IntoView {
    native_select(name, options, Some(label), true)
}
