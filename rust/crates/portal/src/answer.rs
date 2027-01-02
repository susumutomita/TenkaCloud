//! Handing in answers, and opening hints.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_ui::browser::random_hex;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::{Call, Failure, Pending, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Area, Button, Check, Dialog, Field, Foot, Kind, Line, Notice, Panel, Subtitle, Tone,
};
use tenkacloud_ui::points::Points;
use tenkacloud_ui::router::use_router;

use crate::failure::explain;
use crate::model::{Flag, Hint, Lost, Submission};
use crate::played::use_played;
use crate::state::Portal;

/// What the server says about an answer.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Verdict {
    #[serde(rename_all = "camelCase")]
    Ok {
        score_delta: Points,
        total_score: Points,
    },
    #[serde(rename_all = "camelCase")]
    AlreadyScored { total_score: Points },
    #[serde(rename_all = "camelCase")]
    Wrong {
        score_delta: Points,
        total_score: Points,
        wrong_count: u64,
        message: Option<String>,
    },
}

/// Hands in one answer after the other. Sending the same one again after a lost reply counts once.
#[derive(Clone, Copy)]
struct Sender {
    portal: Portal,
    problem: StoredValue<String>,
    flag: StoredValue<Option<String>>,
    pending: StoredValue<Pending>,
    busy: RwSignal<bool>,
    verdict: RwSignal<Option<Verdict>>,
    error: RwSignal<Option<String>>,
}

impl Sender {
    fn new(flag: Option<String>) -> Self {
        let played = use_played();
        Self {
            portal: played.portal,
            problem: played.id,
            flag: StoredValue::new(flag),
            pending: StoredValue::new(Pending::default()),
            busy: RwSignal::new(false),
            verdict: RwSignal::new(None),
            error: RwSignal::new(None),
        }
    }

    async fn send(self, answer: String) -> Result<Verdict, Failure> {
        let mut body = json!({ "problemId": self.problem.get_value(), "flag": answer });
        if let Some(flag) = self.flag.get_value() {
            body["flagId"] = flag.into();
        }
        let mut pending = self.pending.get_value();
        let key = pending.key("", &body, || random_hex(16));
        let _ = self.pending.try_set_value(pending.clone());
        let api = self.portal.api();
        let call = Call::post("portal/me/submit-flag").json(body);
        let answer = api.send::<Verdict>(call.operation(key.clone())).await;
        let verdict = self.portal.check(answer)?;
        pending.done(&key);
        let _ = self.pending.try_set_value(pending);
        Ok(verdict)
    }

    /// `answer` may still have to be made. `lost` replaces the reason of a failure.
    fn hand_in(
        self,
        t: T,
        answer: impl Future<Output = Result<String, String>> + 'static,
        lost: Option<&'static str>,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.error.set(None);
        self.verdict.set(None);
        spawn_local(async move {
            let sent = match answer.await {
                Ok(answer) => self.send(answer).await.map_err(|failure| match lost {
                    Some(key) => t.text(key),
                    None => explain(t, &failure),
                }),
                Err(why) => Err(why),
            };
            // The screen may be another one by now.
            match sent {
                Ok(verdict) => {
                    let _ = self.verdict.try_set(Some(verdict));
                    // A wrong one may have cost points, which the page shows too.
                    self.portal.refresh();
                }
                Err(why) => {
                    let _ = self.error.try_set(Some(why));
                }
            }
            let _ = self.busy.try_set(false);
        });
    }

    fn is_right(self) -> bool {
        let right = |verdict: &Option<Verdict>| matches!(verdict, Some(Verdict::Ok { .. }));
        self.verdict.with(right)
    }
}

/// What came of an answer that did not solve anything.
#[component]
fn Outcome(sender: Sender) -> impl IntoView {
    let t = use_t();
    let verdict = move || match sender.verdict.get()? {
        Verdict::Ok { .. } => None,
        Verdict::AlreadyScored { total_score } => {
            let total = [("total", total_score.to_string())];
            Some(
                view! {
                    <Notice title=t.text(
                        "problem_panel.already_scored_header",
                    )>{t.fill("problem_panel.already_scored_body", total)}</Notice>
                }
                .into_any(),
            )
        }
        Verdict::Wrong {
            score_delta,
            total_score,
            wrong_count,
            message,
        } => {
            let (title, body) = if score_delta < 0 {
                let title = [
                    ("delta", score_delta.to_string()),
                    ("total", total_score.to_string()),
                ];
                let body = [
                    ("count", wrong_count.to_string()),
                    ("penalty", (-score_delta).to_string()),
                ];
                (
                    t.fill("problem_panel.wrong_with_penalty_header", title),
                    t.fill("problem_panel.wrong_with_penalty_body", body),
                )
            } else {
                (
                    t.text("problem_panel.wrong_header"),
                    t.text("problem_panel.wrong_body"),
                )
            };
            let message = message.map(|message| {
                let text = t.fill(
                    "problem_panel.wrong_verifier_message",
                    [("message", message)],
                );
                view! { <p>{text}</p> }
            });
            Some(
                view! {
                    <Notice tone=Tone::Warning title=title>
                        <p>{body}</p>
                        {message}
                    </Notice>
                }
                .into_any(),
            )
        }
    };
    let error = move || {
        sender.error.get().map(|error| {
            view! {
                <Notice tone=Tone::Bad title=t.text("problem_panel.submit_failed_header")>
                    {error}
                </Notice>
            }
        })
    };
    view! {
        {move || verdict().map(|told| view! { <Shown>{told}</Shown> })}
        {move || error().map(|told| view! { <Shown>{told}</Shown> })}
    }
}

/// What has just come about, which nobody should have to look for.
#[component]
pub(crate) fn Shown(#[prop(optional)] middle: bool, children: Children) -> impl IntoView {
    let place = NodeRef::<leptos::html::Div>::new();
    Effect::new(move || {
        if let Some(place) = place.get() {
            spawn_local(async move {
                // The question that led to it closes first, which would stop the way there.
                tenkacloud_ui::browser::sleep(100).await;
                tenkacloud_ui::browser::show(&place, middle);
            });
        }
    });
    view! {
        <div class="stack shown" node_ref=place>
            {children()}
        </div>
    }
}

/// How a problem ended for whoever solved it. An event and a run of one's own say it in the same
/// way and at the same place.
#[component]
pub(crate) fn Won(
    #[prop(into)] earned: String,
    account: Option<(Points, Lost)>,
    /// What else is good to know.
    more: Option<AnyView>,
    /// It has just come about.
    fresh: bool,
    /// What comes next.
    children: Children,
) -> impl IntoView {
    let t = use_t();
    let told = view! {
        <article class="won" role="status">
            <h2>{t.at("play.won")}</h2>
            <strong class="earned">{earned}</strong>
            {account.map(|account| view! { <Accounted account=account /> })}
            {more}
            <div class="row">{children()}</div>
        </article>
    };
    if fresh {
        view! {
            <Celebration />
            <Shown middle=true>{told}</Shown>
        }
        .into_any()
    } else {
        told.into_any()
    }
}

/// Paper that rains for three seconds. Everybody who asked for less motion gets none.
#[component]
pub(crate) fn Celebration() -> impl IntoView {
    // It is in front of the page, so it goes when the last piece is down.
    let falls = RwSignal::new(true);
    Effect::new(move || {
        spawn_local(async move {
            tenkacloud_ui::browser::sleep(4500).await;
            falls.try_set(false);
        });
    });
    let piece = |index: u32| {
        // Spread without a pattern that the eye finds.
        let spread = |step: u32| f64::from((index * step + step / 3) % 100);
        let colors = ["#ff6a32", "#ffb74d", "#4caf50", "#42a5f5", "#ab47bc"];
        let style = format!(
            "left:{}%;width:{:.1}px;height:{:.1}px;background:{};animation-delay:{:.0}ms;animation-duration:{:.0}ms",
            spread(61),
            6.0 + spread(37) / 12.0,
            10.0 + spread(37) / 8.0,
            colors[index as usize % colors.len()],
            spread(23) * 5.0,
            1800.0 + spread(47) * 7.0,
        );
        view! { <i style=style></i> }
    };
    move || {
        falls.get().then(|| {
            view! {
                <div class="celebration" aria-hidden="true">
                    {(0..60).map(piece).collect_view()}
                </div>
            }
        })
    }
}

fn hint_number(t: T, key: &'static str, index: usize) -> String {
    t.fill(key, [("index", (index + 1).to_string())])
}

/// Hints that cost points. `solved` keeps them readable after the answer, because they explain
/// the score.
#[component]
pub fn Hints(
    #[prop(into)] hints: Signal<Vec<Hint>>,
    /// Hints can be opened in any order.
    any_order: bool,
    #[prop(optional, into)] solved: Signal<bool>,
    /// What they cost stands beside them.
    #[prop(optional)]
    accounted: bool,
) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let busy = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let asked = RwSignal::new(None::<(usize, Hint)>);
    // Only what changes is drawn again, so what comes into view stays there.
    let hints = Memo::new(move |_| hints.get());
    let solved = Memo::new(move |_| solved.get());
    // The one that was just paid for comes into view, once.
    let opened = StoredValue::new(None::<String>);
    let reveal = move |id: String| {
        if busy.with_untracked(Option::is_some) {
            return;
        }
        busy.set(Some(id.clone()));
        error.set(None);
        spawn_local(async move {
            let portal = played.portal;
            let problem = played.id.get_value();
            let call = Call::post(path([
                "portal", "me", "problems", &problem, "hints", &id, "reveal",
            ]));
            match portal.check(portal.api().send::<Value>(call).await) {
                Ok(_) => {
                    let _ = opened.try_set_value(Some(id));
                    portal.refresh();
                }
                Err(failure) => {
                    let _ = error.try_set(Some(explain(t, &failure)));
                }
            }
            let _ = busy.try_set(None);
            let _ = asked.try_set(None);
        });
    };
    let shown = move |index: usize, hint: &Hint, solved: bool, locked: bool| {
        if hint.revealed {
            let content = hint.content(t.locale()).cloned().unwrap_or_default();
            let label = hint_number(t, "problem_panel.hint_label", index);
            let text = view! {
                <div class="hint">
                    <div class="row">
                        <strong>{label}</strong>
                        {(hint.penalty > 0).then(|| {
                            let penalty = [("penalty", hint.penalty.to_string())];
                            let paid = t.fill("problem_panel.hint_penalty_note", penalty);
                            view! { <span class="price costs">{paid}</span> }
                        })}
                    </div>
                    <Markdown source=content />
                </div>
            };
            if opened.with_value(|opened| opened.as_ref() == Some(&hint.id)) {
                // The page may ask for its data again at once, which draws the hint a second time.
                spawn_local(async move {
                    tenkacloud_ui::browser::sleep(1000).await;
                    opened.try_set_value(None);
                });
                return view! { <Shown>{text}</Shown> }.into_any();
            }
            return text.into_any();
        }
        let label = hint_number(t, "problem_panel.hint_label", index);
        if solved {
            return view! {
                <p class="faint">
                    <strong>{label}</strong>
                    " "
                    {t.text("problem_panel.hint_left_unopened")}
                </p>
            }
            .into_any();
        }
        let costs = hint.penalty > 0;
        let price = if costs {
            let penalty = [("penalty", hint.penalty.to_string())];
            t.fill("problem_panel.hint_penalty_note", penalty)
        } else {
            t.text("problem_panel.hint_no_penalty_note")
        };
        let hint = hint.clone();
        let id = hint.id.clone();
        let opens = Signal::derive(move || busy.with(|busy| busy.as_ref() == Some(&id)));
        let press = move |()| {
            // Only what costs something is asked about.
            if hint.penalty == 0 {
                reveal(hint.id.clone());
            } else {
                asked.set(Some((index, hint.clone())));
            }
        };
        let before = [("index", index.to_string())];
        let told = if locked {
            let key = "problem_panel.hint_predecessor_required_aria";
            t.fill(key, [("index", index.to_string())])
        } else {
            t.text("problem_panel.hint_reveal_button")
        };
        let why = locked.then(|| {
            let text = t.fill("problem_panel.hint_predecessor_required", before);
            view! { <p class="faint small">{text}</p> }
        });
        view! {
            <div>
                <span class="row">
                    <strong>{label}</strong>
                    <span class="price" class:costs=costs>
                        {price}
                    </span>
                    <Button
                        icon=svg::LOCK_PRIVATE
                        off=locked
                        busy=opens
                        label=told
                        press=press
                    >
                        {t.text("problem_panel.hint_reveal_button")}
                    </Button>
                </span>
                {why}
            </div>
        }
        .into_any()
    };
    let list = move || {
        hints.with(|hints| {
            let solved = solved.get();
            let mut open_so_far = true;
            let shown = hints.iter().enumerate().map(|(index, hint)| {
                let locked = !any_order && !open_so_far;
                open_so_far &= hint.revealed;
                shown(index, hint, solved, locked)
            });
            shown.collect_view()
        })
    };
    let header = move || {
        let revealed = hints.with(|hints| hints.iter().filter(|hint| hint.revealed).count());
        let total = hints.with(Vec::len).to_string();
        t.fill(
            "problem_panel.hint_header",
            [("revealed", revealed.to_string()), ("total", total)],
        )
    };
    let accounted = accounted || played.is_own();
    let paid = move || {
        let opened = |hints: &Vec<Hint>| {
            let opened = hints.iter().filter(|hint| hint.revealed);
            opened.map(|hint| hint.penalty).sum::<Points>()
        };
        let penalty = hints.with(opened);
        (solved.get() && !accounted && penalty > 0).then(|| {
            let penalty = [("penalty", penalty.to_string())];
            view! { <p class="warning">{t.fill("problem_panel.hint_penalty_total", penalty)}</p> }
        })
    };
    let title = Signal::derive(move || {
        let index = asked.with(|asked| asked.as_ref().map_or(0, |(index, _)| *index));
        hint_number(t, "problem_panel.hint_confirm_header", index)
    });
    let question = move || {
        let penalty = asked.with(|asked| asked.as_ref().map(|(_, hint)| hint.penalty));
        let penalty = penalty.unwrap_or_default();
        t.fill(
            "problem_panel.hint_confirm_penalty",
            [("penalty", penalty.to_string())],
        )
    };
    let confirm = move |()| {
        if let Some((_, hint)) = asked.get_untracked() {
            reveal(hint.id);
        }
    };
    let working = Signal::derive(move || busy.with(Option::is_some));
    move || {
        hints.with(|hints| !hints.is_empty()).then(|| {
            view! {
                <div class="hints stack xs">
                    <h3>{header}</h3>
                        {paid} {list}
                        {move || {
                            error
                                .get()
                                .map(|error| {
                                    view! { <p class="bad small" role="alert">{error}</p> }
                                })
                        }}
                </div>
                <Dialog
                    title=title
                    open=Signal::derive(move || asked.with(Option::is_some))
                    close=move |()| asked.set(None)
                >
                    <p>{question}</p>
                    <Foot>
                        <Button kind=Kind::Plain off=working press=move |()| asked.set(None)>
                            {t.at("problem_panel.hint_confirm_cancel")}
                        </Button>
                        <Button kind=Kind::Primary busy=working press=confirm>
                            {t.at("problem_panel.hint_confirm_submit")}
                        </Button>
                    </Foot>
                </Dialog>
            }
        })
    }
}

/// Why it is not all that there was to get.
#[component]
pub(crate) fn Accounted(account: (Points, Lost)) -> impl IntoView {
    let t = use_t();
    let (worth, lost) = account;
    let part = |key: &str, points: Points| {
        (points > Points::default()).then(|| {
            let text = t.fill(key, [("points", points.to_string())]);
            view! { <span>{text}</span> }
        })
    };
    view! {
        <p class="row account">
            {part("play.worth", worth)} {part("play.lost_wrong", lost.wrong)}
            {part("play.lost_hints", lost.hints)}
        </p>
    }
}

/// What comes next after the last answer of a problem in an event. A run of one's own ends with
/// its result instead.
#[component]
fn Onward() -> impl IntoView {
    let t = use_t();
    let router = use_router();
    (!use_played().is_own()).then(|| {
        view! {
            <div>
                <Button kind=Kind::Primary press=move |()| router.go("/problems")>
                    {t.at("problem_panel.another")}
                </Button>
            </div>
        }
    })
}

/// A problem with one answer.
#[component]
pub fn OneAnswer() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let scoring = played.part(|problem| problem.scoring.clone());
    let hints = Signal::derive(move || {
        scoring
            .with(|scoring| scoring.as_ref().map(|scoring| scoring.hints.clone()))
            .unwrap_or_default()
    });
    let any_order = scoring.with_untracked(|scoring| {
        scoring
            .as_ref()
            .is_some_and(crate::model::Scoring::any_order)
    });
    let submitted = Memo::new(move |_| {
        scoring.with(|scoring| {
            scoring
                .as_ref()
                .is_some_and(|scoring| scoring.flag_submitted)
        })
    });
    let sender = Sender::new(None);
    let answer = RwSignal::new(String::new());
    let solved = Memo::new(move |_| submitted.get() || sender.is_right());
    let nothing = RwSignal::new(false);
    // With an answer in the field, handing it in is what comes next.
    Effect::new(move || {
        let typed = answer.with(|answer| !answer.trim().is_empty());
        played.answers.set(typed);
        if typed {
            nothing.set(false);
        }
    });
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let answer = answer.get_untracked();
        nothing.set(answer.trim().is_empty());
        if !answer.trim().is_empty() {
            sender.hand_in(t, async { Ok(answer) }, None);
        }
    };
    let wrong = move || {
        let text = || t.text("problem_panel.answer_missing");
        nothing.get().then(text)
    };
    let browser_catalog = played.portal.config().browser_catalog;
    let result = played.part(|problem| {
        let account = problem.cleared().then(|| problem.account()).flatten();
        (problem.cleared(), problem.score, account)
    });
    let cleared = move || {
        let (counted, score, account) = result.get();
        let total = match sender.verdict.get() {
            Some(Verdict::Ok { total_score, .. }) => {
                let total = [("total", total_score.to_string())];
                let text = t.fill("problem_panel.ok_alert_body", total);
                Some(view! { <p>{text}</p> }.into_any())
            }
            _ => None,
        };
        // The score of the problem comes a moment after the verdict.
        counted.then(|| {
            view! {
                <Won earned=t.points(score) account=account more=total fresh=sender.is_right()>
                    <Onward />
                    {browser_catalog.then(|| view! { <tenkacloud_ui::author::CreateLink /> })}
                </Won>
            }
        })
    };
    let form = move || {
        view! {
            <form class="stack" on:submit=submit>
                <Field label=t.at("play.value") wrong=Signal::derive(wrong)>
                    <Line
                        text=answer
                        example=t.at("problem_panel.flag_placeholder")
                        off=sender.busy
                    />
                </Field>
                <div>
                    {move || {
                        let kind = if played.answers.get() { Kind::Primary } else { Kind::Normal };
                        view! {
                            <Button kind=kind submits=true busy=sender.busy>
                                {t.at("play.check")}
                            </Button>
                        }
                    }}
                </div>
            </form>
            <Outcome sender=sender />
        }
    };
    view! {
        {move || solved.get().then(cleared)}
        {move || (!solved.get()).then(form)}
        <Hints hints=hints any_order=any_order solved=solved accounted=true />
    }
}

type Made = Pin<Box<dyn Future<Output = Result<String, String>>>>;

type Make = dyn Fn(String, BTreeMap<String, String>) -> Made;

/// Makes the answer to a flag out of what is in an editor and all answers typed so far.
#[derive(Clone, Copy)]
pub struct Maker(StoredValue<Rc<Make>, LocalStorage>);

impl Maker {
    pub fn new<F>(make: impl Fn(String, BTreeMap<String, String>) -> F + 'static) -> Self
    where
        F: Future<Output = Result<String, String>> + 'static,
    {
        let make = move |flag, typed| Box::pin(make(flag, typed)) as Made;
        Self(StoredValue::new_local(Rc::new(make)))
    }

    fn make(self, flag: String, typed: BTreeMap<String, String>) -> Made {
        self.0.with_value(|make| make(flag, typed))
    }
}

/// An answer that was right, with what there is to learn from it.
#[component]
fn SolvedFlag(flag: Memo<Flag>) -> impl IntoView {
    let t = use_t();
    let opened = move || {
        flag.with(|flag| {
            let hints = flag.hints.iter().enumerate();
            let opened = hints.filter(|(_, hint)| hint.revealed);
            opened
                .map(|(index, hint)| (index, hint.clone()))
                .collect::<Vec<_>>()
        })
    };
    let count = move || {
        let count = opened().len();
        let key = if count == 1 {
            "multi_flag.review_hint_count_one"
        } else {
            "multi_flag.review_hint_count_other"
        };
        t.fill(key, [("count", count.to_string())])
    };
    let title = Signal::derive(move || {
        let label = flag.with(|flag| flag.label(t.locale()).to_owned());
        t.fill("multi_flag.solved_header", [("label", label)])
    });
    let about = move || {
        let points = flag.with(|flag| flag.points.to_string());
        t.fill(
            "multi_flag.review_summary",
            [("points", points), ("hintCount", count())],
        )
    };
    let writeup = Memo::new(move |_| flag.with(|flag| flag.writeup(t.locale()).cloned()));
    let explained = move || {
        writeup.get().map(|writeup| {
            view! {
                <div>
                    <Subtitle text=t.text("problem_panel.writeup_heading") />
                    <Markdown source=writeup />
                </div>
            }
        })
    };
    let hints = move || {
        let opened = opened();
        if opened.is_empty() {
            return view! { <p class="faint">{t.text("multi_flag.review_no_hints")}</p> }
                .into_any();
        }
        let hint = |(index, hint): (usize, Hint)| {
            let costs = hint.penalty > 0;
            let price = if costs {
                let penalty = [("penalty", hint.penalty.to_string())];
                t.fill("multi_flag.review_hint_penalty", penalty)
            } else {
                t.text("multi_flag.review_hint_no_penalty")
            };
            let content = hint.content(t.locale()).cloned().unwrap_or_default();
            view! {
                <div class="hint">
                    <strong>{hint_number(t, "problem_panel.hint_label", index)}</strong>
                    " "
                    <span class="price" class:costs=costs>
                        {price}
                    </span>
                    <Markdown source=content />
                </div>
            }
        };
        opened.into_iter().map(hint).collect_view().into_any()
    };
    view! {
        <Panel minor=true
            title=title
            about=Signal::derive(about)
        >
            <div class="stack s">{explained} {hints}</div>
        </Panel>
    }
}

/// Reuse the same read-only hint and per-answer reviews after a solo win.
#[component]
pub fn ReviewedAnswers() -> impl IntoView {
    let played = use_played();
    let scoring = played.part(|problem| problem.scoring.clone());
    move || {
        let scoring = scoring.get()?;
        let flags = scoring
            .flags
            .into_iter()
            .filter(|flag| flag.solved)
            .map(|flag| {
                let flag = Memo::new(move |_| flag.clone());
                view! {<SolvedFlag flag=flag />}
            })
            .collect_view();
        // Hints that nobody opened have nothing to say here.
        let hints = scoring.hints.iter().any(|hint| hint.revealed).then(|| {
            view! {
                <Hints
                    hints=Signal::stored(scoring.hints.clone())
                    any_order=false
                    solved=Signal::stored(true)
                />
            }
        });
        Some(view! {
            {flags}
            {hints}
        })
    }
}

/// Everything typed so far, by flag. The answers belong to the whole form, because the editor
/// needs all of them for each one.
type Typed = RwSignal<HashMap<String, String>>;

#[component]
fn OpenFlag(
    flag: Memo<Flag>,
    any_order: bool,
    typed: Typed,
    make: Option<Maker>,
    solved: Callback<()>,
) -> impl IntoView {
    let t = use_t();
    let id = flag.with_untracked(|flag| flag.id.clone());
    let sender = Sender::new(Some(id.clone()));
    Effect::new(move || {
        if sender.is_right() {
            solved.run(());
        }
    });
    let long = flag.with_untracked(|flag| flag.input.as_deref() == Some("multiline"));
    let edited = long && make.is_some();
    let id = StoredValue::new(id);
    let before = typed.with_untracked(|typed| typed.get(&*id.read_value()).cloned());
    let text = RwSignal::new(before.unwrap_or_default());
    let change = move |text: String| {
        typed.update(|typed| {
            typed.insert(id.get_value(), text);
        });
    };
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let all = typed.get_untracked();
        let answer = all.get(&*id.read_value()).cloned().unwrap_or_default();
        if answer.trim().is_empty() && !edited {
            return;
        }
        match make {
            Some(make) => {
                let made = make.make(id.get_value(), all.into_iter().collect());
                sender.hand_in(t, made, None);
            }
            None => sender.hand_in(t, async { Ok(answer) }, None),
        }
    };
    let label = Signal::derive(move || flag.with(|flag| flag.label(t.locale()).to_owned()));
    let field = move || {
        if edited {
            view! { <span class="faint">{t.at("multi_flag.editor_source_description")}</span> }
                .into_any()
        } else if long {
            view! {
                <Area
                    text=text
                    rows=10
                    example=t.at("problem_panel.flag_placeholder")
                    off=sender.busy
                    change=change
                />
            }
            .into_any()
        } else {
            view! {
                <Line
                    text=text
                    example=t.at("problem_panel.flag_placeholder")
                    off=sender.busy
                    change=change
                />
            }
            .into_any()
        }
    };
    let points = move || [("points", flag.with(|flag| flag.points.to_string()))];
    let hints = Signal::derive(move || flag.with(|flag| flag.hints.clone()));
    view! {
        <form class="stack" on:submit=submit>
            <Field label=label>{field()}</Field>
            <div>
                <Button submits=true busy=sender.busy>
                    {move || t.fill("multi_flag.submit_button", points())}
                </Button>
            </div>
        </form>
        <Outcome sender=sender />
        <Hints hints=hints any_order=any_order />
    }
}

/// A problem with several answers, each with points of its own.
#[component]
pub fn Answers(#[prop(optional_no_strip)] make: Option<Maker>) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let scoring = played.part(|problem| problem.scoring.clone());
    let any_order = scoring.with_untracked(|scoring| {
        scoring
            .as_ref()
            .is_some_and(crate::model::Scoring::any_order)
    });
    let flags = Memo::new(move |_| {
        scoring
            .with(|scoring| scoring.as_ref().map(|scoring| scoring.flags.clone()))
            .unwrap_or_default()
    });
    let typed = Typed::default();
    // Each right answer rains anew.
    let celebrations = RwSignal::new(0);
    let row = move |(index, first): (usize, Flag)| {
        let flag = Memo::new(move |before: Option<&Flag>| {
            let now = flags.with(|flags| flags.get(index).cloned());
            now.unwrap_or_else(|| before.unwrap_or(&first).clone())
        });
        // The server takes a moment to say it too.
        let answered = RwSignal::new(false);
        let solved = Memo::new(move |_| answered.get() || flag.with(|flag| flag.solved));
        let celebrate = Callback::new(move |()| {
            answered.set(true);
            celebrations.update(|count| *count += 1);
        });
        move || {
            if solved.get() {
                view! { <SolvedFlag flag=flag /> }.into_any()
            } else {
                view! {
                    <OpenFlag
                        flag=flag
                        any_order=any_order
                        typed=typed
                        make=make
                        solved=celebrate
                    />
                }
                .into_any()
            }
        }
    };
    let progress = move || {
        flags.with(|flags| {
            let solved = flags.iter().filter(|flag| flag.solved).count();
            let all = !flags.is_empty() && solved == flags.len();
            let title = t.fill(
                "multi_flag.progress_header",
                [
                    ("solved", solved.to_string()),
                    ("total", flags.len().to_string()),
                ],
            );
            let (tone, body) = if all {
                (Tone::Good, "multi_flag.all_solved_body")
            } else {
                (Tone::Info, "multi_flag.progress_body")
            };
            view! {
                <Notice tone=tone title=title>
                    {t.text(body)}
                </Notice>
                {all.then(|| view! { <Onward /> })}
            }
        })
    };
    view! {
        {move || (celebrations.get() > 0).then(|| view! { <Celebration /> })}
        {progress}
        <For
            each=move || flags.get().into_iter().enumerate()
            key=|(_, flag)| flag.id.clone()
            children=row
        />
    }
}

/// A problem that is worked on elsewhere, and only handed in here.
#[component]
pub fn Study() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let submission = played.part(|problem| problem.submission.clone());
    let first = submission.get_untracked()?;
    let sender = Sender::new(None);
    let answer = RwSignal::new(String::new());
    let checked = RwSignal::new(HashMap::<String, bool>::new());
    let accepted = Memo::new(move |_| {
        let known = submission.with(|submission| submission.as_ref().is_some_and(|it| it.solved));
        let sent = |verdict: &Option<Verdict>| {
            matches!(
                verdict,
                Some(Verdict::Ok { .. } | Verdict::AlreadyScored { .. })
            )
        };
        known || sender.verdict.with(sent)
    });
    let study = StoredValue::new(first.clone());
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let answer = answer.get_untracked();
        let answer = study.with_value(|study| {
            checked.with_untracked(|checked| envelope(study, answer.trim(), checked))
        });
        sender.hand_in(t, async { Ok(answer) }, Some("study.error"));
    };
    let check = move |name: String| {
        let label = t.fill("study.check", [("name", name.clone())]);
        let mine = name.clone();
        let on = move || checked.with(|checked| checked.get(&mine) == Some(&true));
        let change = move |on| {
            checked.update(|checked| {
                checked.insert(name.clone(), on);
            });
        };
        view! {
            <Check on=Signal::derive(on) change=change off_limits=sender.busy>
                {label}
            </Check>
        }
    };
    let field = move || {
        if study.with_value(Submission::is_report) {
            let checks = study.with_value(|study| study.checks.clone());
            return checks.into_iter().map(check).collect_view().into_any();
        }
        view! {
            <Field label=t.at("study.answer")>
                <Line text=answer off=sender.busy />
            </Field>
        }
        .into_any()
    };
    let wrong = move || {
        let wrong = |verdict: &Option<Verdict>| matches!(verdict, Some(Verdict::Wrong { .. }));
        sender.verdict.with(wrong).then(|| {
            view! { <Notice tone=Tone::Warning>{t.at("study.wrong")}</Notice> }
        })
    };
    let form = move || {
        view! {
            <form class="stack" on:submit=submit>
                {field()}
                <div>
                    <Button submits=true busy=sender.busy>
                        {t.at("study.submit")}
                    </Button>
                </div>
            </form>
            {wrong}
        }
    };
    let assurance = if first.is_report() {
        "study.assurance"
    } else {
        "study.answer_assurance"
    };
    let name = format!("{}-{}.json", played.id.get_value(), first.edition);
    let save = move |()| {
        study.with_value(|study| {
            tenkacloud_ui::browser::download(&name, "application/json", &study.artifact);
        });
    };
    Some(view! {
        <Notice>{t.at(assurance)}</Notice>
        <p>
            <span class="faint">{t.at("study.edition")}</span>
            " "
            <code>{first.edition.clone()}</code>
        </p>
        <div>
            <Button press=save>{t.at("study.artifact")}</Button>
        </div>
        {move || {
            if accepted.get() {
                view! {
                    <Notice tone=Tone::Good>{t.at("study.accepted")}</Notice>
                    <Onward />
                }
                .into_any()
            } else {
                form().into_any()
            }
        }}
        {move || {
            sender.error.get().map(|error| view! { <Notice tone=Tone::Bad>{error}</Notice> })
        }}
    })
}

/// What is handed in for a study, always with the edition it was made for.
fn envelope(study: &Submission, answer: &str, checked: &HashMap<String, bool>) -> String {
    let edition = &study.edition;
    if !study.is_report() {
        return json!({ "edition": edition, "answer": answer }).to_string();
    }
    let checks = study.checks.iter().map(|name| {
        let on = checked.get(name).copied().unwrap_or(false);
        (name.clone(), on.into())
    });
    let checks: serde_json::Map<String, Value> = checks.collect();
    json!({ "edition": edition, "checks": checks }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::played::Played;
    use crate::testing::{played, problem};

    fn hint(id: &str, revealed: bool) -> Value {
        let mut hint = json!({ "id": id, "penalty": 10, "revealed": revealed });
        if revealed {
            hint["content"] = format!("content of `{id}`").into();
        }
        hint
    }

    #[test]
    fn opens_hints_in_their_order() {
        let scoring = json!({
            "kind": "flag", "points": 100,
            "hints": [hint("a", true), hint("b", false), hint("c", false)],
        });
        played(problem("p", json!({ "scoring": scoring })), |shown| {
            let html = view! { <OneAnswer /> }.to_html();
            assert!(html.contains("content of <code>a</code>"), "{html}");
            let button = format!(">{}<", shown.t.text("problem_panel.hint_reveal_button"));
            let buttons: Vec<_> = html
                .match_indices(&button)
                .map(|(place, _)| place)
                .collect();
            let [second, third] = buttons[..] else {
                panic!("{html}");
            };
            let start = |place: usize| html[..place].rfind("<button").expect("a button");
            assert!(!html[start(second)..second].contains(" disabled"), "{html}");
            assert!(html[start(third)..third].contains(" disabled"), "{html}");
        });
    }

    #[test]
    fn asks_for_the_answer_before_it_offers_hints() {
        let scoring = json!({ "kind": "flag", "points": 100, "hints": [hint("a", false)] });
        for local in [true, false] {
            let view = json!({
                "localPlay": local, "problems": [problem("p", json!({ "scoring": scoring }))],
            });
            crate::testing::screen(view, |shown| {
                let problem = shown.portal.problem("job-p").expect("the problem");
                Played::provide(shown.portal, problem);
                let html = view! { <OneAnswer /> }.to_html();
                let place = |key| html.find(&shown.t.text(key)).expect(key);
                assert!(
                    place("play.value") < place("problem_panel.hint_reveal_button"),
                    "{html}"
                );
            });
        }
    }

    #[test]
    fn keeps_the_price_of_hints_after_the_answer() {
        let scoring = json!({
            "kind": "flag", "points": 100, "flagSubmitted": true,
            "hints": [hint("a", true), hint("b", false)],
        });
        let solved = problem("p", json!({ "scoring": scoring, "score": 85 }));
        played(solved, |shown| {
            let html = view! { <OneAnswer /> }.to_html();
            for (key, points) in [("play.lost_hints", "10"), ("play.lost_wrong", "5")] {
                let lost = shown.t.fill(key, [("points", points.to_owned())]);
                assert!(html.contains(&lost), "{html}");
            }
            let unopened = shown.t.text("problem_panel.hint_left_unopened");
            assert!(
                html.contains(&unopened) && !html.contains("<form"),
                "{html}"
            );
        });
    }

    #[test]
    fn shows_what_was_solved_next_to_what_is_open() {
        let flag = |id: &str, solved: bool| {
            json!({ "id": id, "label": format!("label {id}"), "points": 5, "solved": solved,
                "writeup": solved.then_some("because **so**") })
        };
        let scoring = json!({ "kind": "multi-flag", "flags": [flag("a", true), flag("b", false)] });
        played(problem("p", json!({ "scoring": scoring })), |_| {
            let html = view! { <Answers /> }.to_html();
            assert!(html.contains("<strong>so</strong>"), "{html}");
            assert_eq!(html.matches("<form").count(), 1);
            assert!(html.contains("1 / 2"), "{html}");
        });
    }

    #[test]
    fn hands_in_every_check_of_a_report() {
        let study: Submission = serde_json::from_value(json!({
            "edition": "v1", "artifact": "{}", "points": 5, "solved": false,
            "kind": "self-report", "checks": ["a", "b"],
        }))
        .expect("submission");
        let checked = HashMap::from([("a".to_owned(), true)]);
        assert_eq!(
            envelope(&study, "", &checked),
            r#"{"edition":"v1","checks":{"a":true,"b":false}}"#
        );
    }
}
