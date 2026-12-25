//! The field for what somebody wants to learn, and what it finds.

use leptos::prelude::*;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Field, More};

use crate::catalog::Problem;
use crate::purpose::{about, rank};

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
    let search = move |()| {
        let wish = wish.get_untracked();
        if wish.trim().is_empty() {
            return;
        }
        let ranked = among.with_untracked(|among| {
            let known = among
                .iter()
                .map(|problem| (&*problem.id, about(t, problem)));
            rank(&wish, known)
        });
        found.set(Some(ranked));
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
        </More>
    }
}
