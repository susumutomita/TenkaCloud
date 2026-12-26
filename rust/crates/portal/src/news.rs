//! What the organizers tell everybody.

use leptos::prelude::*;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Badge, Loading, Nothing, Notice, Panel, Title, Tone};
use tenkacloud_ui::time::{now, since};

use crate::model::NewsItem;
use crate::state::use_portal;

#[component]
fn Item(item: NewsItem) -> impl IntoView {
    let t = use_t();
    let (tone, name) = if item.severity == "warning" {
        (Tone::Bad, "notifications.severity_warning")
    } else {
        (Tone::Info, "notifications.severity_info")
    };
    let when = format!(
        "{} ({})",
        item.occurred_at,
        since(Some(&item.occurred_at), now(), t.locale())
    );
    view! {
        <Panel title=item.title actions=move || view! { <Badge tone=tone>{t.text(name)}</Badge> }>
            <div class="stack xs">
                <p class="as-written said">{item.body}</p>
                <p class="faint small">{when}</p>
            </div>
        </Panel>
    }
}

#[component]
pub fn NewsPage() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    // Whoever reads this page has seen what is on it.
    Effect::new(move || {
        let latest = portal.news.with(|news| {
            let item = news.as_ref()?.items.first()?;
            Some(item.occurred_at.clone())
        });
        if let Some(latest) = latest {
            portal.mark_seen(&latest);
        }
    });
    let list = move || {
        match portal.news.get() {
        Some(news) if news.items.is_empty() => view! {
            <Panel>
                <Nothing title=t.text("notifications.empty_header") about=t.text("notifications.empty_hint") />
            </Panel>
        }
        .into_any(),
        Some(news) => news
            .items
            .into_iter()
            .map(|item| view! { <Item item=item /> })
            .collect_view()
            .into_any(),
        None if portal.news_error.with(Option::is_none) => {
            view! { <Loading text=t.at("notifications.loading") /> }.into_any()
        }
        None => ().into_any(),
    }
    };
    let error = move || {
        portal.news_error.get().map(|error| {
            view! {
                <Notice tone=Tone::Bad title=t.text("notifications.fetch_failed")>{error}</Notice>
            }
        })
    };
    view! {
        <Title text=t.at("notifications.header") about=t.at("notifications.header_description") />
        {error}
        {list}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;
    use crate::testing::screen;

    #[test]
    fn shows_what_was_written_as_text() {
        screen(json!({}), |shown| {
            let news = json!({ "eventId": "e1", "items": [{
                "notificationId": "n", "title": "Break", "body": "a\n<b>b</b>",
                "severity": "warning", "occurredAt": "2026-01-01T00:00:00Z",
            }] });
            shown.portal.news.set(from_value(news).expect("news"));
            let html = view! { <NewsPage /> }.to_html();
            assert!(html.contains("a\n&lt;b&gt;b&lt;/b&gt;"), "{html}");
            assert!(html.contains(">Warning<"), "{html}");
        });
    }
}
