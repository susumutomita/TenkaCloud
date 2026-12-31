//! When the competition starts and ends, and when its environments come and go.

use leptos::prelude::*;
use serde_json::{Value, json};
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{
    Button, Columns, Confirm, Dialog, Fact, Field, Foot, Kind, Line, Notice, Panel, Radios, Tone,
};
use tenkacloud_ui::time;

use super::overview::scoring_badge;
use super::{plainly, use_environments, use_watched, why_not_ended};
use crate::catalog::use_offers;
use crate::model::{Event, JobStatus, Phase, Status};

/// What has a time of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    Start,
    End,
    Deploy,
    Teardown,
}

struct Wording {
    title: &'static str,
    about: &'static str,
    action: &'static str,
    /// What stands before the other moment that this one depends on.
    beside: &'static str,
}

impl Moment {
    fn field(self) -> &'static str {
        match self {
            Self::Start => "startsAt",
            Self::End => "endsAt",
            Self::Deploy => "deployAt",
            Self::Teardown => "teardownAt",
        }
    }

    fn of(self, event: &Event) -> Option<String> {
        match self {
            Self::Start => event.starts_at.clone(),
            Self::End => event.ends_at.clone(),
            Self::Deploy => event.deploy_at.clone(),
            Self::Teardown => event.teardown_at.clone(),
        }
    }

    fn beside(self) -> Option<Self> {
        match self {
            Self::Start => None,
            Self::End => Some(Self::Start),
            Self::Deploy | Self::Teardown => Some(Self::End),
        }
    }

    fn wording(self) -> Wording {
        match self {
            Self::Start => Wording {
                title: "event_detail.modal_schedule_header",
                about: "event_detail.modal_schedule_body",
                action: "event_detail.modal_schedule_confirm_label",
                beside: "",
            },
            Self::End => Wording {
                title: "event_detail.modal_endsat_header",
                about: "event_detail.modal_endsat_body",
                action: "event_detail.modal_schedule_confirm_label",
                beside: "event_detail.modal_endsat_starts_at_hint",
            },
            Self::Deploy => Wording {
                title: "event_detail.modal_deploy_schedule_header",
                about: "event_detail.modal_deploy_schedule_body",
                action: "event_detail.modal_deploy_schedule_confirm",
                beside: "event_detail.modal_deploy_ends_at_hint",
            },
            Self::Teardown => Wording {
                title: "event_detail.modal_teardown_schedule_header",
                about: "event_detail.modal_teardown_schedule_body",
                action: "event_detail.modal_teardown_schedule_confirm",
                beside: "event_detail.modal_teardown_ends_at_hint",
            },
        }
    }

    /// The moment that somebody picked, or why it cannot be.
    fn judge(self, picked: &str, event: &Event, now: i64) -> Result<i64, &'static str> {
        let at = match time::moments_of(picked)[..] {
            [at] => at,
            [] => return Err("event_detail.error_time_skipped"),
            _ => return Err("event_detail.error_time_twice"),
        };
        if at < now - 60_000 {
            return Err(match self {
                Self::Start => "event_detail.error_startsat_past",
                Self::End => "event_detail.error_endsat_past",
                Self::Deploy => "event_detail.error_deploy_past",
                Self::Teardown => "event_detail.error_teardown_past",
            });
        }
        match self {
            Self::End if event.starts().is_some_and(|start| at <= start) => {
                Err("event_detail.error_endsat_before_start")
            }
            Self::Deploy if event.ends().is_some_and(|end| at > end) => {
                Err("event_detail.error_deploy_after_ends")
            }
            Self::Teardown if event.ends().is_some_and(|end| at < end) => {
                Err("event_detail.error_teardown_before_ends")
            }
            _ => Ok(at),
        }
    }
}

/// A moment as the server keeps it, and what the clock on the wall shows then.
fn moment(at: &str, zone: Option<&str>) -> impl IntoView + use<> {
    let wall = zone.and_then(|zone| time::in_zone(at, zone));
    view! {
        <div>
            <code class="exact">{at.to_owned()}</code>
            {wall.map(|wall| view! { <div class="faint small">{wall}</div> })}
        </div>
    }
}

#[component]
fn Pick(moment: Moment, asked: RwSignal<Option<Moment>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let organizations = watched.console.config().organizations;
    let picked = RwSignal::new(String::new());
    let judged = Memo::new(move |_| {
        let picked = picked.get();
        let judge = |event: &Event| moment.judge(&picked, event, time::now());
        (!picked.is_empty()).then(|| watched.event.with(judge))
    });
    let wrong = move || {
        let judged = judged.get()?;
        judged.err().map(|key| t.text(key))
    };
    let send = move |()| {
        let Some(Ok(at)) = judged.get_untracked() else {
            return;
        };
        let mut change = json!({ moment.field(): tenkacloud_core::js::iso(at) });
        if let Some(zone) = time::zone().filter(|_| organizations) {
            change["timeZone"] = zone.into();
        }
        let call = watched.call(Call::patch, "schedule").json(change);
        watched.make("pick", call, plainly, move || asked.set(None));
    };
    let words = moment.wording();
    let beside = moment.beside().and_then(|beside| {
        let at = watched.event.with_untracked(|event| beside.of(event))?;
        Some(view! {
            <p class="faint small">{t.text(words.beside)} ": " <code>{at}</code></p>
        })
    });
    let failed = move || {
        watched
            .failed
            .get()
            .map(|failed| view! { <Notice tone=Tone::Bad>{failed}</Notice> })
    };
    let off = move || watched.off().get() || !matches!(judged.get(), Some(Ok(_)));
    view! {
        {failed}
        <p>{t.at(words.about)}</p>
        {beside}
        <Field label=t.at("event_detail.modal_moment_label") wrong=Signal::derive(wrong)>
            <Line
                text=picked
                kind="datetime-local"
                wrong=Signal::derive(move || matches!(judged.get(), Some(Err(_))))
            />
        </Field>
        <Foot>
            <Button press=move |()| asked.set(None)>{t.at("event_detail.modal_cancel")}</Button>
            <Button
                kind=Kind::Primary
                off=Signal::derive(off)
                busy=watched.is_busy("pick")
                press=send
            >
                {t.at(words.action)}
            </Button>
        </Foot>
    }
}

/// What the length of the competition is chosen from: minutes, or one of these words.
const LENGTHS: [&str; 4] = ["10", "20", "40", "90"];

/// The minutes of a length, if it has some.
fn minutes_of(chosen: &str, typed: &str) -> Result<Option<u32>, ()> {
    let minutes = match chosen {
        "keep" | "none" => return Ok(None),
        "custom" => typed.trim(),
        minutes => minutes,
    };
    let minutes = minutes
        .parse()
        .ok()
        .filter(|minutes| (5..=240).contains(minutes));
    minutes.map(Some).ok_or(())
}

#[component]
fn StartNow(open: RwSignal<bool>) -> impl IntoView {
    let watched = use_watched();
    let offers = use_offers();
    let reserved = watched
        .event
        .with_untracked(|event| event.reserved_end(time::now()));
    let is_shared = watched.event.with_untracked(|event| {
        offers.catalog.with_untracked(|catalog| {
            let find = |id: &str| catalog.as_ref()?.find(id);
            let mut problems = event.problems.iter();
            problems.any(|problem| {
                find(&problem.problem_id).is_some_and(crate::catalog::Problem::is_shared)
            })
        })
    });
    let submit = move |minutes: Option<u32>| {
        let mut change = json!({ "startNow": true });
        if let Some(minutes) = minutes {
            change["durationMinutes"] = minutes.into();
        }
        let call = watched.call(Call::patch, "schedule").json(change);
        watched.make("start", call, plainly, move || open.set(false));
    };
    let failed = move || {
        watched
            .failed
            .get()
            .map(|failed| view! { <Notice tone=Tone::Bad>{failed}</Notice> })
    };
    view! {
        {failed}
        <StartChoice open=open reserved=reserved is_shared=is_shared
            off=watched.off() busy=watched.is_busy("start") submit=submit />
    }
}

#[component]
pub(crate) fn StartChoice(
    open: RwSignal<bool>,
    reserved: Option<String>,
    is_shared: bool,
    off: Signal<bool>,
    busy: Signal<bool>,
    #[prop(into)] submit: Callback<Option<u32>>,
) -> impl IntoView {
    let t = use_t();
    let first = match (&reserved, is_shared) {
        (Some(_), _) => "keep",
        // A battle of all teams wears out without an end in sight.
        (None, true) => LENGTHS[0],
        (None, false) => "none",
    };
    let chosen = RwSignal::new(first.to_owned());
    let typed = RwSignal::new(String::new());
    let minutes = move || chosen.with(|chosen| typed.with(|typed| minutes_of(chosen, typed)));
    let wrong = move || {
        let is_wrong = !typed.with(|typed| typed.trim().is_empty()) && minutes().is_err();
        is_wrong.then(|| t.text("event_detail.start_now_custom_error"))
    };
    let options = move || {
        let preset = |minutes: &str| {
            let text = [("minutes", minutes.to_owned())];
            let text = t.fill("event_detail.start_now_length_minutes", text);
            (minutes.to_owned(), text, String::new())
        };
        let mut options: Vec<_> = LENGTHS.into_iter().map(preset).collect();
        let custom = t.text("event_detail.start_now_length_custom");
        options.push(("custom".into(), custom, String::new()));
        options.push(match &reserved {
            None => (
                "none".into(),
                t.text("event_detail.start_now_length_none"),
                t.text("event_detail.start_now_length_none_description"),
            ),
            Some(end) => (
                "keep".into(),
                t.text("event_detail.start_now_length_keep"),
                t.fill(
                    "event_detail.start_now_length_keep_description",
                    [("endsAt", end.clone())],
                ),
            ),
        });
        options
    };
    let start = move |()| {
        let Ok(minutes) = untrack(minutes) else {
            return;
        };
        submit.run(minutes);
    };
    let custom = move || {
        (chosen.with(|chosen| chosen == "custom")).then(|| {
            view! {
                <Field
                    label=t.at("event_detail.start_now_custom_label")
                    note=t.at("event_detail.start_now_custom_constraint")
                    wrong=Signal::derive(wrong)
                >
                    <Line
                        text=typed
                        kind="number"
                        wrong=Signal::derive(move || wrong().is_some())
                    />
                </Field>
            }
        })
    };
    view! {
        <p>{t.at("event_detail.start_now_body")}</p>
        <Field label=t.at("event_detail.start_now_length_label") group=true>
            <Radios
                name="length"
                options=Signal::derive(options)
                chosen=chosen
                choose=move |length| chosen.set(length)
            />
        </Field>
        {custom}
        <Foot>
            <Button press=move |()| open.set(false)>{t.at("event_detail.modal_cancel")}</Button>
            <Button
                kind=Kind::Primary
                off=Signal::derive(move || off.get() || minutes().is_err())
                busy=busy
                press=start
            >
                {t.at("event_detail.start_now_confirm")}
            </Button>
        </Foot>
    }
}

/// What kept the clock from doing what was reserved.
#[component]
fn Held() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let held = watched.of(|event| {
        let held = event.held_start.as_ref()?;
        let waiting = event.unready_teams().join(", ");
        Some((held.starts_at.clone(), waiting))
    });
    let error = watched.of(|event| event.schedule_error.clone());
    let held = move || {
        let (starts, waiting) = held.get()?;
        let teams = if waiting.is_empty() {
            t.text("event_detail.held_all_ready")
        } else {
            t.fill("event_detail.held_teams", [("teams", waiting)])
        };
        Some(view! {
            <Notice tone=Tone::Warning title=t.at("event_detail.held_header")>
                <p>{t.fill("event_detail.held_body", [("startsAt", starts)])}</p>
                <p>{teams}</p>
            </Notice>
        })
    };
    let error = move || {
        let error = error.get()?;
        let title = t.text(&format!("event_detail.schedule_error_{}", error.operation));
        let about = [("message", error.message), ("since", error.since)];
        Some(view! {
            <Notice tone=Tone::Bad title=Signal::stored(title)>
                {t.fill("event_detail.schedule_error_body", about)}
            </Notice>
        })
    };
    view! {
        {held}
        {error}
    }
}

/// How long before the end the ranking is hidden.
#[component]
fn Freeze(#[prop(into)] closed: Signal<bool>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let now = watched.of(|event| event.scoreboard_freeze_minutes);
    let typed = RwSignal::new(String::new());
    let wrong = RwSignal::new(None::<String>);
    let save = move |()| {
        let minutes = typed.with_untracked(|typed| typed.trim().parse::<u32>());
        let Some(minutes) = minutes.ok().filter(|minutes| *minutes <= 180) else {
            wrong.set(Some(t.text("event_detail.error_freeze_range")));
            return;
        };
        wrong.set(None);
        let change = json!({ "scoreboardFreezeMinutes": minutes });
        let call = watched.call(Call::patch, "schedule").json(change);
        watched.make("freeze", call, plainly, move || typed.set(String::new()));
    };
    let current = Signal::derive(move || match now.get() {
        Some(minutes) => {
            let minutes = [("minutes", minutes.to_string())];
            t.fill("event_detail.freeze_current_minutes", minutes)
        }
        None => t.text("event_detail.freeze_current_default"),
    });
    let empty = move || typed.with(|typed| typed.trim().is_empty());
    view! {
        <Fact label=t.at("event_detail.freeze_label")>
            <div class="row narrow">
                <span class="faint small">{current}</span>
                <Line
                    text=typed
                    kind="number"
                    label=t.text("event_detail.freeze_label")
                    example=t.text("event_detail.freeze_placeholder")
                    off=closed
                />
                <Button
                    off=Signal::derive(move || {
                        watched.off().get() || closed.get() || empty()
                    })
                    busy=watched.is_busy("freeze")
                    press=save
                >
                    {t.at("event_detail.freeze_save")}
                </Button>
            </div>
            <div class="bad small" role="alert">
                {wrong}
            </div>
        </Fact>
    }
}

/// The time at which something happens by itself, where the server can do that.
#[component]
fn Automatic(moment: Moment, asked: RwSignal<Option<Moment>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let at = watched.of(move |event| moment.of(event));
    let zone = watched.of(|event| event.time_zone.clone());
    let (label, none, choose) = if moment == Moment::Deploy {
        (
            "event_detail.deploy_at_label",
            "event_detail.deploy_at_none",
            "event_detail.deploy_at_choose",
        )
    } else {
        (
            "event_detail.teardown_at_label",
            "event_detail.teardown_at_none",
            "event_detail.teardown_at_choose",
        )
    };
    let forget = move |()| {
        let change = json!({ moment.field(): Value::Null });
        let call = watched.call(Call::patch, "schedule").json(change);
        watched.make("forget", call, plainly, || ());
    };
    let pick = move |()| {
        watched.failed.set(None);
        asked.set(Some(moment));
    };
    let shown = move || match at.get() {
        Some(at) => self::moment(&at, zone.get().as_deref()).into_any(),
        None => view! { <p class="faint small">{t.text(none)}</p> }.into_any(),
    };
    view! {
        <Fact label=t.at(label)>
            {shown}
            <div class="row">
                <Button off=watched.off() press=pick>
                    {t.at(choose)}
                </Button>
                {move || {
                    at.get()
                        .map(|_| {
                            view! {
                                <Button off=watched.off() press=forget>
                                    {t.at("event_detail.schedule_clear")}
                                </Button>
                            }
                        })
                }}
            </div>
        </Fact>
    }
}

/// Whether environments are left that could be removed.
fn is_removable(event: &Event) -> bool {
    let gone = |job: &crate::model::Job| job.status == JobStatus::Deleted;
    match event.status {
        Status::Archived => false,
        Status::Teardown => event.jobs().any(|job| !gone(job)),
        _ => event.jobs().next().is_some(),
    }
}

const TYPED: &str = "DELETE";

#[component]
pub(super) fn Removal(open: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let environments = use_environments();
    let typed = RwSignal::new(String::new());
    let (teams, problems) = watched
        .event
        .with_untracked(|event| (event.teams.len(), event.problems.len()));
    let size = [
        ("teamCount", teams.to_string()),
        ("problemCount", problems.to_string()),
    ];
    let is_typed = move || typed.with(|typed| typed.trim().eq_ignore_ascii_case(TYPED));
    let remove = move |()| {
        open.set(false);
        environments.remove();
    };
    view! {
        <Notice
            tone=Tone::Warning
            title=t.at("event_detail.modal_teardown_blast_radius_header")
        >
            {t.fill("local_host.modal_teardown_blast_radius_body", size)}
        </Notice>
        <p>{t.at("local_host.modal_teardown_body")}</p>
        <p class="faint small">{t.at("local_host.modal_teardown_extra")}</p>
        <Field
            label=t.at("event_detail.modal_teardown_confirm_input_label")
            about=t.at("event_detail.modal_teardown_confirm_input_description")
        >
            <Line text=typed example=TYPED />
        </Field>
        <Foot>
            <Button press=move |()| open.set(false)>{t.at("event_detail.modal_cancel")}</Button>
            <Button
                kind=Kind::Primary
                off=Signal::derive(move || watched.off().get() || !is_typed())
                press=remove
            >
                {t.at("event_detail.modal_teardown_confirm")}
            </Button>
        </Foot>
    }
}

/// Setting the environments up and removing them.
#[component]
fn Supply(asked: RwSignal<Option<Moment>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let environments = use_environments();
    let automatic = watched.console.config().organizations;
    let status = watched.of(|event| event.status);
    let deployable = watched.of(|event| {
        !event.teams.is_empty()
            && match event.status {
                Status::Draft | Status::Deploying => true,
                Status::Teardown => event.starts_at.is_none(),
                _ => false,
            }
    });
    let is_paused = watched.of(|event| {
        let stopped = |job: &crate::model::Job| job.status == JobStatus::Stopped;
        event.status == Status::Deploying && event.jobs().any(stopped)
    });
    let is_begun = watched.of(|event| event.jobs().next().is_some());
    let removable = watched.of(is_removable);
    let removing = RwSignal::new(false);
    let hint = move || match deployable.get() {
        true => t.text("local_host.deploy_hint"),
        false => t.text("local_host.deploy_done_hint"),
    };
    let deploy = move || {
        let kind = if status.get() == Status::Draft {
            Kind::Primary
        } else {
            Kind::Normal
        };
        let text = move || match is_begun.get() {
            true => t.text("local_host.deploy_retry"),
            false => t.text("event_detail.deploy_at_now"),
        };
        view! {
            <Button
                kind=kind
                off=Signal::derive(move || watched.off().get() || !deployable.get())
                busy=watched.is_busy("deploy")
                press=move |()| environments.deploy(false)
            >
                {text}
            </Button>
        }
    };
    let by_hand = if automatic {
        "event_detail.teardown_manual_hint"
    } else {
        "local_host.no_schedules"
    };
    view! {
        {move || {
            (automatic && status.get() == Status::Draft)
                .then(|| view! { <Automatic moment=Moment::Deploy asked=asked /> })
        }}
        <Fact label=t.at("local_host.deploy_label")>
            <p class="faint small">{hint}</p>
            {move || {
                is_paused
                    .get()
                    .then(|| {
                        view! {
                            <p class="bad small">{t.at("local_host.deploy_stopped_hint")}</p>
                        }
                    })
            }}
            <div class="row">{deploy}</div>
        </Fact>
        {move || {
            (automatic && !matches!(status.get(), Status::Teardown | Status::Archived))
                .then(|| view! { <Automatic moment=Moment::Teardown asked=asked /> })
        }}
        <Fact label=t.at("local_host.teardown_label")>
            <p class="faint small">{t.at(by_hand)}</p>
            <div class="row">
                <Button
                    off=Signal::derive(move || watched.off().get() || !removable.get())
                    busy=watched.is_busy("teardown")
                    press=move |()| removing.set(true)
                >
                    {t.at("event_detail.teardown_at_now")}
                </Button>
            </div>
        </Fact>
        <Dialog
            title=t.at("event_detail.modal_teardown_header")
            open=removing
            close=move |()| removing.set(false)
        >
            <Removal open=removing />
        </Dialog>
    }
}

#[component]
pub fn Schedule() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let zone = watched.of(|event| event.time_zone.clone());
    let closed = watched.of(|event| event.status.is_over());
    let starts = watched.of(|event| event.starts_at.clone());
    let ends = watched.of(|event| event.ends_at.clone());
    let asked = RwSignal::new(None::<Moment>);
    let starting = RwSignal::new(false);
    let off = Signal::derive(move || watched.off().get() || closed.get());
    let pick = move |moment: Moment| {
        move |()| {
            watched.failed.set(None);
            asked.set(Some(moment));
        }
    };
    let at = move |at: Memo<Option<String>>, none: &'static str| {
        move || match at.get() {
            Some(at) => moment(&at, zone.get().as_deref()).into_any(),
            None => view! { <p class="faint small">{t.text(none)}</p> }.into_any(),
        }
    };
    // Where nothing else has to be done first, this is what to do next.
    let start = move || {
        let is_next = watched.phase.get() == Phase::Ready && starts.get().is_none();
        let kind = if is_next { Kind::Primary } else { Kind::Normal };
        view! {
            <Button
                kind=kind
                off=off
                press=move |()| {
                    watched.failed.set(None);
                    starting.set(true);
                }
            >
                {t.at("event_detail.starts_at_now")}
            </Button>
        }
    };
    let ending = RwSignal::new(false);
    let end = move |()| {
        ending.set(false);
        // The server ends it by its own clock.
        let call = watched.call(Call::post, "end").json(json!({}));
        watched.make("end", call, why_not_ended, || ());
    };
    let title = Signal::derive(move || {
        let title = asked.get().map(|moment| moment.wording().title);
        title.map(|key| t.text(key)).unwrap_or_default()
    });
    view! {
        <Panel
            title=t.at("event_detail.schedule_header")
            about=t.at("event_detail.schedule_description")
        >
            <Held />
            <Columns>
                <Fact label=t.at("event_detail.starts_at_label")>
                    {at(starts, "event_detail.starts_at_unset")}
                    <div class="row">
                        <Button off=off press=pick(Moment::Start)>
                            {t.at("event_detail.starts_at_pick")}
                        </Button>
                        {start}
                    </div>
                </Fact>
                <Fact label=t.at("event_detail.ends_at_label")>
                    {at(ends, "event_detail.ends_at_unset")}
                    <div class="row">
                        <Button off=off press=pick(Moment::End)>
                            {t.at("event_detail.ends_at_pick")}
                        </Button>
                        <Button
                            off=off
                            busy=watched.is_busy("end")
                            press=move |()| ending.set(true)
                        >
                            {t.at("event_detail.ends_at_now")}
                        </Button>
                    </div>
                </Fact>
            </Columns>
            <Fact label=t.at("event_detail.scoring_status_label")>
                <div>{scoring_badge(t, watched)}</div>
            </Fact>
            <Freeze closed=closed />
            <Supply asked=asked />
        </Panel>
        <Dialog
            title=t.at("event_detail.start_now_header")
            open=starting
            close=move |()| starting.set(false)
        >
            <StartNow open=starting />
        </Dialog>
        <Dialog
            title=title
            open=Signal::derive(move || asked.with(Option::is_some))
            close=move |()| asked.set(None)
        >
            {move || asked.get().map(|moment| view! { <Pick moment=moment asked=asked /> })}
        </Dialog>
        <Confirm
            title=t.at("event_detail.modal_end_event_header")
            open=ending
            action=t.at("event_detail.modal_end_event_confirm")
            off=watched.off()
            act=end
        >
            <p>{t.at("event_detail.modal_end_event_body")}</p>
            <p class="small bad">{t.at("event_detail.modal_end_event_extra")}</p>
        </Confirm>
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::detail;
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, event, problem};

    #[test]
    fn a_time_fits_the_others() {
        let now = tenkacloud_core::js::parse_date("2026-01-01T00:00:00Z").expect("a date");
        let set = json!({ "startsAt": "2026-01-01T10:00:00Z", "endsAt": "2026-01-01T12:00:00Z" });
        let set = event(set);
        let judge = |moment: Moment, picked| moment.judge(picked, &set, now);
        assert_eq!(
            judge(Moment::Start, "2026-01-01T09:00"),
            Ok(now + 9 * 60 * 60_000)
        );
        // Whoever picks the current minute means now.
        assert!(judge(Moment::Start, "2025-12-31T23:59").is_ok());
        assert_eq!(
            judge(Moment::Start, "2025-12-31T23:58"),
            Err("event_detail.error_startsat_past")
        );
        assert_eq!(
            judge(Moment::End, "2026-01-01T10:00"),
            Err("event_detail.error_endsat_before_start")
        );
        assert!(judge(Moment::Deploy, "2026-01-01T12:00").is_ok());
        assert_eq!(
            judge(Moment::Deploy, "2026-01-01T12:01"),
            Err("event_detail.error_deploy_after_ends")
        );
        assert!(judge(Moment::Teardown, "2026-01-01T12:00").is_ok());
        assert_eq!(
            judge(Moment::Teardown, "2026-01-01T11:59"),
            Err("event_detail.error_teardown_before_ends")
        );
    }

    #[test]
    fn a_competition_lasts_minutes_or_until_somebody_ends_it() {
        assert_eq!(minutes_of("none", ""), Ok(None));
        assert_eq!(minutes_of("20", "7"), Ok(Some(20)));
        assert_eq!(minutes_of("custom", " 240 "), Ok(Some(240)));
        for wrong in ["", "4", "241", "5.5", "-5"] {
            assert_eq!(minutes_of("custom", wrong), Err(()));
        }
    }

    #[test]
    fn only_what_is_there_can_be_removed() {
        let of = |status: &str, jobs: Value| {
            let jobs = json!({ "status": status, "deploymentsByProblem": { "p1": jobs } });
            is_removable(&event(jobs))
        };
        let gone = json!([{ "jobId": "j", "teamId": "t1", "status": "DELETED" }]);
        assert!(!of("TEARDOWN", gone.clone()) && of("ENDED", gone));
        assert!(!of("DRAFT", json!([])));
        let failed = json!([{ "jobId": "j", "teamId": "t1", "status": "FAILED" }]);
        assert!(of("TEARDOWN", failed.clone()) && !of("ARCHIVED", failed));
    }

    #[test]
    fn offers_reservations_where_the_server_keeps_them() {
        detail(
            json!({ "status": "DRAFT", "deploymentsByProblem": {} }),
            |_| {
                let page = view! { <Schedule /> }.to_html();
                assert!(page.contains("予約デプロイ・自動撤収はありません"));
                assert!(!page.contains("配置日時を指定") && page.contains("即座にデプロイ"));
            },
        );
        let held = json!({
            "status": "DEPLOYING", "timeZone": "UTC", "teardownAt": "2026-01-02T00:00:00Z",
            "heldStart": { "startsAt": "2026-01-01T00:00:00Z" },
            "scheduleError": { "operation": "teardown", "since": "10:00", "message": "no answer" },
        });
        crate::testing::screen_of(
            |config| config.organizations = true,
            |shown| {
                super::super::tests::watch(&shown, held);
                let page = view! { <Schedule /> }.to_html();
                assert!(page.contains("開始を保留しています") && page.contains("no answer"));
                assert!(page.contains("予約を取り消す") && page.contains("(UTC)"));
            },
        );
    }

    #[test]
    fn a_battle_of_all_teams_gets_an_end() {
        let first = |shared: bool, added: Value| {
            let mut chosen = String::new();
            detail(added, |watched| {
                let offers = Offers::provide(watched.console);
                let runtime = json!({ "runtime": if shared { "coordination" } else { "docker" } });
                offers
                    .catalog
                    .set(Some(catalog(vec![problem("p1", runtime)])));
                let page = view! { <StartNow open=RwSignal::new(true) /> }.to_html();
                let checked = page.split("<label").find(|label| label.contains("checked"));
                chosen = checked.unwrap_or_default().to_owned();
            });
            chosen
        };
        assert!(first(true, json!({})).contains("10 分"));
        assert!(first(false, json!({})).contains("終了時刻を決めない"));
        let ends = json!({ "endsAt": "2026-01-01T12:00:00Z" });
        assert!(first(true, ends).contains("予約済みの終了時刻"));
    }
}
