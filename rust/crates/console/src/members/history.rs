//! What members did.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Cell, Loading, Notice, Panel, Row, Table, Tone};
use tenkacloud_ui::time::local;

use crate::state::use_console;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    at: String,
    actor: String,
    action: String,
    target: String,
    cloud_access_until: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Page {
    items: Vec<Entry>,
    /// Where the earlier entries begin, if there are any.
    before: Option<i64>,
}

#[component]
fn Entries(entries: RwSignal<Vec<Entry>>) -> impl IntoView {
    let t = use_t();
    let row = |entry: Entry| {
        view! {
            <Row>
                <Cell>{local(&entry.at)}</Cell>
                <Cell>
                    <code>{entry.actor}</code>
                </Cell>
                <Cell>
                    <code>{entry.action}</code>
                </Cell>
                <Cell>
                    <code>{entry.target}</code>
                </Cell>
                <Cell>{entry.cloud_access_until.map(|until| local(&until))}</Cell>
            </Row>
        }
    };
    let rows = move || entries.get().into_iter().map(row).collect_view();
    let heads = [
        "members.col_at",
        "members.col_actor",
        "members.col_operation",
        "members.col_target",
        "members.col_cloud_access",
    ];
    view! { <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows /> }
}

#[component]
pub fn History() -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let entries = RwSignal::new(Vec::new());
    let earlier = RwSignal::new(None::<i64>);
    let (busy, failed) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let load = move || {
        busy.set(true);
        failed.set(None);
        spawn_local(async move {
            let call = match earlier.get_untracked() {
                Some(before) => Call::get("history").query("before", &before.to_string()),
                None => Call::get("history"),
            };
            match console.send::<Page>(call).await {
                Ok(page) => {
                    earlier.try_set(page.before);
                    entries.try_update(|entries| entries.extend(page.items));
                }
                Err(failure) => drop(failed.try_set(Some(failure.to_string()))),
            }
            busy.try_set(false);
        });
    };
    Effect::new(load);
    let is_empty = Memo::new(move |_| entries.with(Vec::is_empty));
    let shown = move || match (is_empty.get(), busy.get(), failed.with(Option::is_some)) {
        (false, ..) => view! { <Entries entries=entries /> }.into_any(),
        (true, true, _) => view! { <Loading /> }.into_any(),
        (true, false, true) => ().into_any(),
        (true, false, false) => {
            view! { <p class="faint">{t.at("members.history_empty")}</p> }.into_any()
        }
    };
    let more = Memo::new(move |_| earlier.with(Option::is_some));
    view! {
        <Panel>
            {move || failed.get().map(|why| view! { <Notice tone=Tone::Bad>{why}</Notice> })}
            {shown}
            {move || {
                more.get()
                    .then(|| {
                        view! {
                            <div class="row">
                                <Button busy=busy press=move |()| load()>
                                    {t.at("members.history_earlier")}
                                </Button>
                            </div>
                        }
                    })
            }}
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::screen;

    #[test]
    fn tells_who_did_what() {
        screen(|_| {
            let page = json!({ "items": [{
                "at": "2026-01-01T00:00:00Z", "actor": "m1", "action": "member.show-out",
                "target": "m2", "cloudAccessUntil": "2026-01-01T01:00:00Z",
            }], "before": 5 });
            let page: Page = serde_json::from_value(page).expect("a page");
            assert_eq!(page.before, Some(5));
            let entries = RwSignal::new(page.items);
            let page = view! { <Entries entries=entries /> }.to_html();
            assert!(page.contains("member.show-out") && page.contains("m2"));
        });
    }
}
