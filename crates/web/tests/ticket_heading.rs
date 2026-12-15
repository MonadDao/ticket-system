//! Server-rendered output contracts for untrusted titles and status labels.

use leptos::prelude::*;
use ticket_web::tickets::{Status, TicketHeading, TicketStatusBadge};

#[test]
fn title_is_text_even_when_it_contains_markup() {
    let title = "<script>1</script> & A".to_owned();
    let html = view! { <TicketHeading title=title status=Status::Open/> }.to_html();
    assert!(html.contains("&lt;script&gt;1&lt;/script&gt; &amp; A"));
    assert!(!html.contains("<script"));
    assert!(html.contains("待处理"));
}

#[test]
fn every_status_has_visible_text_and_matching_colors() {
    for (status, label, classes) in [
        (Status::Open, "待处理", "bg-status-open text-status-open-fg"),
        (
            Status::Closed,
            "已关闭",
            "bg-status-closed text-status-closed-fg",
        ),
    ] {
        let html = view! { <TicketStatusBadge status=status/> }.to_html();
        assert!(html.contains(label), "{html}");
        assert!(html.contains(classes), "{html}");
    }
}
