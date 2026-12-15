use leptos::prelude::*;

pub(crate) fn document(title: impl Into<String>, content: impl IntoView) -> String {
    let title = title.into();
    let html = view! {
        <html lang="zh-CN">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <link rel="stylesheet" href="/assets/workspace.css"/>
                <title>{title}</title>
            </head>
            <body>{content}</body>
        </html>
    }
    .to_html();
    format!("<!doctype html>{html}")
}
