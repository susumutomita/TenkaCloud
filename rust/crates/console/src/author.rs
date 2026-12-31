//! An author hands the topic to their agent. The host never runs generated code.
use leptos::prelude::*;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Copy, Kind};
use tenkacloud_ui::router::use_router;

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
pub fn Invitation() -> impl IntoView {
    let t = use_t();
    view! {<aside class="card stack make-challenge">
        <h3>{t.at("create.title")}</h3>
        <p>{t.at("create.idea")}</p>
        <div><CreateLink /></div>
    </aside>}
}

#[component]
pub fn Create() -> impl IntoView {
    let t = use_t();
    let topic = RwSignal::new(String::new());
    let text = Signal::derive(move || topic.with(|s| prompt(t, s)));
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
        <p>{t.at("create.paste")}</p>
    </section>}
}
