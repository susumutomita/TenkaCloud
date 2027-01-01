//! An author hands the topic to their agent. The host never runs generated code.
use crate::i18n::{T, use_t};
use crate::parts::{Button, Copy, External, Kind};
use crate::router::use_router;
use leptos::prelude::*;

/// The same menu entry on a local host and in a standalone browser.
pub const NAV: &str = "create.nav";

fn prompt(t: T, topic: &str) -> String {
    t.fill("create.prompt", [("topic", topic.trim().to_owned())])
}

#[component]
pub fn CreateLink() -> impl IntoView {
    let router = use_router();
    let t = use_t();
    view! {<Button press=move |()|router.go("/create")>{t.at("create.title")}</Button>}
}

#[component]
pub fn Create() -> impl IntoView {
    let t = use_t();
    let topic = RwSignal::new(String::new());
    let text = Signal::derive(move || topic.with(|s| prompt(t, s)));
    let language = if t.ja() { "ja" } else { "en" };
    let claude = format!("https://code.claude.com/docs/{language}/terminal-guide");
    view! {<section class="stack">
        <h1>{t.at("create.title")}</h1>
        <p>{t.at("create.idea")}</p>
        <div class="card stack make-challenge">
            <label for="topic"><strong>{t.at("create.question")}</strong></label>
            <textarea id="topic" rows="4" placeholder=t.at("create.example")
                on:input=move |e|topic.set(event_target_value(&e))></textarea>
            <fieldset disabled=move ||topic.with(|s|s.trim().is_empty())>
                <Copy kind=Kind::Primary label=t.at("create.copy") text=text />
            </fieldset>
        </div>
        <h2>{t.at("create.then")}</h2>
        <ol class="steps">
            <li><div>{t.at("create.open")}
                <p class="row small"><span>{t.at("create.get")}</span>
                    <External to=claude>"Claude Code"</External>
                    <External to="https://developers.openai.com/codex/cli">"Codex"</External></p>
            </div></li>
            <li><div>{t.at("create.paste")}</div></li>
            <li><div>{t.at("create.done")}</div></li>
        </ol>
    </section>}
}
