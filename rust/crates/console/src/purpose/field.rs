//! The field for what somebody wants to learn, and what it finds.

use leptos::prelude::*;
use leptos::task::spawn_local;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, External, Field, More, Notice, Tone};

use super::meaning::{ABOUT, Document, Meaning, Stage, Trouble};
use super::{about, described, rank};
use crate::catalog::Problem;

/// A model that finds more than the words do. It is large, so nobody gets it without asking.
#[component]
fn Closer(meaning: Meaning) -> impl IntoView {
    let t = use_t();
    let forgotten = RwSignal::new(false);
    let stage = meaning.stage;
    let is_off = Signal::derive(move || stage.get() == Stage::Off);
    let said = move || match stage.get() {
        Stage::Off if forgotten.get() => Some(t.text("purpose.forgotten")),
        Stage::Off => None,
        Stage::Loading(None) => Some(t.text("purpose.preparing")),
        Stage::Loading(Some(percent)) => {
            let percent = [("percent", percent.to_string())];
            Some(t.fill("purpose.loading", percent))
        }
        Stage::Reading { done, all } => {
            let counts = [("done", done.to_string()), ("count", all.to_string())];
            Some(t.fill("purpose.reading", counts))
        }
        Stage::Ready => Some(t.text("purpose.ready")),
    };
    let trouble = move || {
        let (title, why) = match meaning.trouble.get()? {
            Trouble::Silent => ("purpose.silent", None),
            Trouble::Failed(why) => ("purpose.failed", Some(why)),
        };
        Some(view! {
            <Notice tone=Tone::Bad title=t.text(title)>
                {why.map(|why| view! { <p class="small">{why}</p> })}
            </Notice>
        })
    };
    let prepare = move || match Meaning::is_possible() {
        true => view! {
            <Button
                off=Signal::derive(move || !is_off.get())
                press=move |()| {
                    forgotten.set(false);
                    spawn_local(meaning.load());
                }
            >
                {t.at("purpose.prepare")}
            </Button>
        }
        .into_any(),
        false => view! { <p>{t.at("purpose.impossible")}</p> }.into_any(),
    };
    let forget = move |()| {
        spawn_local(async move {
            let gone = meaning.forget().await;
            forgotten.try_set(gone);
        });
    };
    view! {
        <More title=t.at("purpose.closer")>
            <p>{t.at("purpose.closer_about")}</p>
            <p>
                <External to=ABOUT>{t.at("purpose.model")}</External>
            </p>
            <div class="row">
                {prepare}
                {move || {
                    (!is_off.get())
                        .then(|| {
                            view! {
                                <Button press=move |()| {
                                    meaning.stop()
                                }>{t.at("purpose.stop")}</Button>
                            }
                        })
                }} <Button off=Signal::derive(move || !is_off.get()) press=forget>
                    {t.at("purpose.forget")}
                </Button>
            </div>
            <p role="status">{said}</p>
            {trouble}
        </More>
    }
}

/// The server and other sites never see what is typed here.
#[component]
pub fn PurposeSearch(
    /// The problems that other filters leave.
    among: Memo<Vec<Problem>>,
    /// The identifiers of what fits, the best first.
    found: RwSignal<Option<Vec<String>>>,
) -> impl IntoView {
    let t = use_t();
    let wish = RwSignal::new(String::new());
    let meaning = Meaning::new();
    let is_reading = move || matches!(meaning.stage.get(), Stage::Reading { .. });
    let search = move |()| {
        let wish = wish.get_untracked();
        let stage = meaning.stage.get_untracked();
        if wish.trim().is_empty() || matches!(stage, Stage::Reading { .. }) {
            return;
        }
        if stage != Stage::Ready {
            let ranked = among.with_untracked(|among| {
                let known = among.iter();
                rank(
                    &wish,
                    known.map(|problem| (&*problem.id, about(t, problem))),
                )
            });
            return found.set(Some(ranked));
        }
        let document = |problem: &Problem| Document {
            id: problem.id.clone(),
            text: described(t, problem),
        };
        let documents = among.with_untracked(|among| among.iter().map(document).collect());
        spawn_local(async move {
            if let Some(ranked) = meaning.rank(&wish, documents).await {
                found.try_set(Some(ranked));
            }
        });
    };
    let count = move || {
        let count = ("count", among.with(Vec::len).to_string());
        t.fill("purpose.about", [count])
    };
    let said = move || {
        let found = found.with(|found| found.as_ref().map(Vec::len))?;
        Some(if found == 0 {
            t.text("purpose.nothing")
        } else {
            t.fill("purpose.found", [("count", found.to_string())])
        })
    };
    view! {
        <More title=t.at("purpose.title")>
            <Field label=t.at("purpose.wish") about=Signal::derive(count)>
                <textarea
                    rows="2"
                    maxlength="2000"
                    placeholder=t.at("purpose.example")
                    prop:value=wish
                    on:input=move |event| wish.set(event_target_value(&event))
                    on:keydown=move |event| {
                        // Enter also ends the conversion of Japanese text.
                        if event.key() == "Enter" && !event.shift_key() && !event.is_composing()
                            && event.key_code() != 229
                        {
                            event.prevent_default();
                            search(());
                        }
                    }
                ></textarea>
            </Field>
            <div class="row">
                <Button
                    off=Signal::derive(move || wish.with(|wish| wish.trim().is_empty()))
                    busy=Signal::derive(is_reading)
                    press=search
                >
                    {t.at("purpose.search")}
                </Button>
                {move || {
                    found
                        .with(Option::is_some)
                        .then(|| {
                            view! {
                                <Button press=move |()| {
                                    found.set(None)
                                }>{t.at("purpose.clear")}</Button>
                            }
                        })
                }}
            </div>
            <p role="status">{said}</p>
            <Closer meaning=meaning />
        </More>
    }
}
