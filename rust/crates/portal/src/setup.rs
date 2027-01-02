//! Choosing the name of the team.

use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use tenkacloud_core::js::{length, trim};
use tenkacloud_ui::brand::BrandMark;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Dialog, Field, Foot, Kind, Line};
use tenkacloud_ui::router::use_router;
use tenkacloud_ui::shell::Languages;

use crate::state::use_portal;

const LONGEST: usize = 40;

/// What is wrong with a name: letters, digits, spaces, `_`, `-` and Japanese are fine.
fn wrong(name: &str) -> Option<&'static str> {
    let fits = |letter: char| {
        letter.is_ascii_alphanumeric()
            || " _-".contains(letter)
            || ('\u{3040}'..='\u{30ff}').contains(&letter)
            || ('\u{4e00}'..='\u{9fff}').contains(&letter)
    };
    match trim(name) {
        "" => Some("team_setup.err_empty"),
        name if length(name) > LONGEST => Some("team_setup.err_long"),
        _ if !name.chars().all(fits) => Some("team_setup.err_char"),
        _ => None,
    }
}

#[component]
fn Steps() -> impl IntoView {
    let t = use_t();
    let step = |class, mark, name| {
        view! {
            <span class=class>
                <span class="dot">{mark}</span>
                <span class="t">{t.at(name)}</span>
            </span>
        }
    };
    view! {
        <div class="rail">
            <div class="inner">
                {step("step done", "✓", "team_setup.step_signin")} <span class="line"></span>
                {step("step active", "2", "team_setup.step_name")} <span class="line"></span>
                {step("step", "3", "team_setup.step_start")}
            </div>
        </div>
    }
}

/// How the name will look in the ranking. The other rows are invented.
#[component]
fn Preview(name: Signal<String>) -> impl IntoView {
    let t = use_t();
    let rank = move |rank: u8| t.fill("home.rank", [("rank", rank.to_string())]);
    let you = move || {
        let name = name.with(|name| trim(name).to_owned());
        if name.is_empty() {
            view! { <span class="ph">{t.text("team_setup.placeholder_name")}</span> }.into_any()
        } else {
            view! { {name} " " <span class="tag">{t.text("scoreboard.you_suffix")}</span> }
                .into_any()
        }
    };
    view! {
        <div class="preview">
            <div class="ttl">
                {t.at("team_setup.preview_title")}
            </div>
            <div class="board">
                <div class="row you">
                    <span class="rank">{rank(1)}</span>
                    <span class="nm">{you}</span>
                    <span class="pt">{t.points("8,420")}</span>
                </div>
                <div class="row">
                    <span class="rank">{rank(2)}</span>
                    <span class="nm">"team-honnoji"</span>
                    <span class="pt">{t.points("7,990")}</span>
                </div>
                <div class="row">
                    <span class="rank">{rank(3)}</span>
                    <span class="nm">"team-sekigahara"</span>
                    <span class="pt">{t.points("7,710")}</span>
                </div>
            </div>
        </div>
    }
}

/// Changes the name from wherever somebody is, and leaves them there.
#[component]
pub fn Rename(open: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let current = move || {
        let session = portal.session.read_untracked();
        session.as_ref().map(|session| session.team_name.clone())
    };
    let name = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let failure = RwSignal::new(None::<String>);
    let done = RwSignal::new(None::<String>);
    Effect::new(move || {
        if open.get() {
            name.set(current().unwrap_or_default());
            failure.set(None);
            done.set(None);
        }
    });
    let problem = Signal::derive(move || {
        let wrong = name.with(|name| wrong(name)).map(|key| t.text(key));
        failure.get().or(wrong)
    });
    let same = move || name.with(|name| Some(trim(name).to_owned())) == current();
    let off = Signal::derive(move || same() || name.with(|name| wrong(name).is_some()));
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let chosen = name.with_untracked(|name| trim(name).to_owned());
        if off.get_untracked() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        failure.set(None);
        spawn_local(async move {
            match portal.rename(&chosen).await {
                Ok(()) => drop(done.try_set(Some(chosen))),
                Err(refused) => {
                    let why = match refused.status() {
                        400 => t.text("team_setup.validation_failed"),
                        _ => refused.to_string(),
                    };
                    failure.try_set(Some(why));
                }
            }
            busy.try_set(false);
        });
    };
    let close = move |()| open.set(false);
    let inside = move || match done.get() {
        Some(name) => view! {
            <p role="status">{t.fill("team_setup.edit_done", [("name", name)])}</p>
            <Foot>
                <Button kind=Kind::Primary press=close>{t.at("parts.close")}</Button>
            </Foot>
        }
        .into_any(),
        None => view! {
            <form class="stack" on:submit=submit>
                <p>{t.at("team_setup.edit_description")}</p>
                <Field
                    label=t.at("team_setup.field_label")
                    note=t.at("team_setup.field_constraint")
                    wrong=problem
                >
                    <Line text=name off=busy />
                </Field>
                <Foot>
                    <Button kind=Kind::Plain off=busy press=close>
                        {t.at("team_setup.cancel_button")}
                    </Button>
                    <Button kind=Kind::Primary submits=true off=off busy=busy>
                        {t.at("team_setup.edit_submit_button")}
                    </Button>
                </Foot>
            </form>
        }
        .into_any(),
    };
    view! {
        <Dialog title=t.at("team_setup.edit_title") open=open close=close>
            {inside}
        </Dialog>
    }
}

/// The first thing a team does.
#[component]
pub fn Setup() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let name = RwSignal::new(String::new());
    let touched = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let failure = RwSignal::new(None::<String>);
    let problem = move || name.with(|name| wrong(name)).filter(|_| touched.get());
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        touched.set(true);
        let chosen = name.with_untracked(|name| trim(name).to_owned());
        if wrong(&chosen).is_some() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        failure.set(None);
        spawn_local(async move {
            match portal.rename(&chosen).await {
                Ok(()) => router.go("/"),
                Err(refused) if refused.status() == 400 => {
                    failure.set(Some(t.text("team_setup.validation_failed")));
                }
                Err(refused) => failure.set(Some(refused.to_string())),
            }
            busy.set(false);
        });
    };
    let field_class = move || match problem() {
        Some(_) => "input err",
        None if touched.get() => "input ok",
        None => "input",
    };
    let count_class = move || {
        if name.with(|name| length(name) > LONGEST - 8) {
            "count warn"
        } else {
            "count"
        }
    };
    let remark = move || match problem() {
        Some(key) => view! {
            <div class="error-line" role="alert">
                <span class="x">"!"</span>
                {t.text(key)}
            </div>
        }
        .into_any(),
        None => view! { <div class="rules">{t.at("team_setup.field_constraint")}</div> }.into_any(),
    };
    view! {
        <div class="tc-team-setup">
            <header class="topbar">
                <div class="brand">
                    <BrandMark size=20 />
                    <span>"TenkaCloud"</span>
                    <span class="sep">"—"</span>
                    <span class="event">{t.at(portal.config().title())}</span>
                </div>
                <Languages />
            </header>
            <Steps />
            <div class="stage">
                <form class="card" on:submit=submit novalidate>
                    <div class="eyebrow">
                        <span class="mk">
                            <BrandMark size=14 />
                        </span>
                        {t.at("team_setup.eyebrow")}
                    </div>
                    <h1>{t.at("team_setup.title")}</h1>
                    <p class="sub">{t.at("team_setup.description")}</p>
                    {move || {
                        failure
                            .get()
                            .map(|failure| {
                                view! {
                                    <div class="error-line" role="alert">
                                        <span class="x">"!"</span>
                                        {failure}
                                    </div>
                                }
                            })
                    }}
                    <div class="field">
                        <label class="label" for="team-name">
                            {t.at("team_setup.field_label")}
                        </label>
                        <p class="desc">{t.at("team_setup.field_description")}</p>
                        <div class=field_class>
                            <input
                                id="team-name"
                                type="text"
                                prop:value=name
                                autofocus
                                maxlength="80"
                                spellcheck="false"
                                placeholder=t.at("team_setup.field_placeholder")
                                disabled=busy
                                on:input=move |event| {
                                    name.set(event_target_value(&event));
                                    touched.set(true);
                                }
                                on:blur=move |_| {
                                    touched.try_set(true);
                                }
                            />
                            <span class=count_class>
                                {move || name.with(|name| format!("{}/{LONGEST}", length(name)))}
                            </span>
                        </div>
                        <div class="meta">{remark}</div>
                    </div>
                    <Preview name=name.into() />
                    <div class="actions">
                        <button
                            class="submit"
                            type="submit"
                            disabled=move || busy.get() || name.with(|name| wrong(name).is_some())
                        >
                            {t.at("team_setup.submit_button")}
                        </button>
                    </div>
                    <p class="changelater">{t.at("team_setup.changelater")}</p>
                </form>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::screen;

    #[test]
    fn takes_the_names_that_the_ranking_can_show() {
        for good in ["team 1", "天下-チーム_A", " A "] {
            assert_eq!(wrong(good), None, "{good}");
        }
        assert_eq!(wrong("  "), Some("team_setup.err_empty"));
        assert_eq!(wrong(&"a".repeat(41)), Some("team_setup.err_long"));
        assert_eq!(wrong("a<b>"), Some("team_setup.err_char"));
        assert_eq!(wrong("a\u{3000}b"), Some("team_setup.err_char"));
    }

    #[test]
    fn changes_a_name_without_the_steps_of_the_first_time() {
        screen(json!({}), |_| {
            let html = view! { <Setup /> }.to_html();
            assert!(html.contains("rail"), "{html}");
            // Whoever changes the name stays on the page where they are.
            let html = view! { <Rename open=RwSignal::new(true) /> }.to_html();
            assert!(html.contains("dialog") && !html.contains("rail"), "{html}");
        });
    }
}
