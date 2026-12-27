use std::sync::LazyLock;

use leptos::prelude::*;
use sha2::{Digest, Sha256};

pub(crate) const CSS: &str = include_str!("../styles/generated/workspace.css");
pub(crate) static CSS_PATH: LazyLock<String> =
    LazyLock::new(|| format!("/assets/workspace-{:x}.css", Sha256::digest(CSS.as_bytes())));

pub(crate) fn document(title: impl Into<String>, content: impl IntoView) -> String {
    let title = title.into();
    let html = view! {
        <html lang="zh-CN">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <link rel="stylesheet" href=CSS_PATH.as_str()/>
                <title>{title}</title>
            </head>
            <body>{content}</body>
        </html>
    }
    .to_html();
    format!("<!doctype html>{html}")
}
