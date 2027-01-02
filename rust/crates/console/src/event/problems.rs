//! The problems of an event: how far their environments are, a new match of a battle, and what
//! they may reach on the internet.

use std::collections::BTreeMap;

use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Badge, Button, Cell, Check, Confirm, Notice, Panel, Row, Table, Tone};
use tenkacloud_ui::time::local;

use super::use_watched;
use crate::catalog::{Problem, use_offers};
use crate::model::{Counts, JobStatus};
use crate::source::Source;

fn environments(t: T, counts: Counts) -> impl IntoView {
    if counts.all == 0 {
        let none = t.text("event_detail.deploy_status_undeployed");
        return view! { <span class="faint small">{none}</span> }.into_any();
    }
    // What waits for a participant is as good as what runs.
    let prepared = [
        ("prepared", (counts.ready + counts.stopped).to_string()),
        ("total", counts.all.to_string()),
        ("running", counts.ready.to_string()),
        ("stopped", counts.stopped.to_string()),
    ];
    let badge = |count: usize, tone, key| {
        (count > 0).then(|| {
            let text = t.fill(key, [("count", count.to_string())]);
            view! { <Badge tone=tone>{text}</Badge> }
        })
    };
    view! {
        <span>{t.fill("local_host.progress_counts", prepared)}</span>
        " "
        {badge(counts.failed, Tone::Bad, "event_detail.deploy_status_failed_badge")}
        " "
        {badge(counts.moving, Tone::Info, "event_detail.deploy_status_in_flight")}
    }
    .into_any()
}

#[component]
fn ProblemSet() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let offers = use_offers();
    let problems = watched.of(move |event| {
        let row = |problem: &crate::model::Target| {
            let counts = Counts::of(event.jobs_of(&problem.problem_id).iter());
            (
                problem.problem_id.clone(),
                offers.event_name(t, problem),
                counts,
                problem.bundled_simulator.clone(),
            )
        };
        event.problems.iter().map(row).collect::<Vec<_>>()
    });
    let title = Signal::derive(move || {
        let count = problems.with(Vec::len).to_string();
        t.fill("event_detail.problemset_header", [("count", count)])
    });
    let row = move |(id, name, counts, simulator): (String, String, Counts, Option<String>)| {
        view! {
            <Row>
                <Cell>
                    <div class="stack xxs">
                        <span>{name}</span>
                        <span>
                            <code>{id}</code>
                            {simulator.map(|name| view! { <Badge tone=Tone::Info>{format!("TenkaCloudSimulator · {name}")}</Badge> })}
                        </span>
                    </div>
                </Cell>
                <Cell>{environments(t, counts)}</Cell>
            </Row>
        }
    };
    let heads = [
        "event_detail.problemset_col_id",
        "event_detail.problemset_col_status",
    ];
    let rows = move || problems.get().into_iter().map(row).collect_view();
    view! {
        <Panel title=title about=t.at("event_detail.problemset_description")>
            <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows />
        </Panel>
    }
}

/// Only organizers who can export this event can append a catalog exercise.
#[component]
fn AddExternal() -> impl IntoView {
    let watched = use_watched();
    let t = use_t();
    let offers = use_offers();
    let done = RwSignal::new(false);
    let choices = move || {
        let items = offers.catalog.with(|catalog| {
            let known = catalog.as_ref()?;
            watched.event.with(|event| {
                if event.scoreboard_file.is_none()
                    || event.status != crate::model::Status::Ready
                    || event.scoring_locked
                    || event.progression_gate.is_some()
                    || event.divisions.is_some()
                {
                    return None;
                }
                Some(
                    known
                        .items
                        .iter()
                        .filter(|item| {
                            item.supports_external
                                && !event.problems.iter().any(|p| p.problem_id == item.id)
                        })
                        .map(|item| (item.id.clone(), item.name(t)))
                        .collect::<Vec<_>>(),
                )
            })
        })?;
        if items.is_empty() {
            return None;
        }
        let buttons = items
            .into_iter()
            .map(move |(id, name)| {
                let add = move |()| {
                    let call = watched
                        .call(Call::post, "problems")
                        .json(json!({"problems":[{"problemId":id}]}));
                    watched.make("add_external", call, super::plainly, move || done.set(true));
                };
                view! { <Button off=watched.off() press=add>{name}</Button> }
            })
            .collect_view();
        Some(
            view! { <Panel title=t.at("local_host.external_add") about=t.at("local_host.external_add_about")>
                <div class="row">{buttons}</div>
            </Panel> },
        )
    };
    view! {
        {choices}
        {move || done.get().then(|| view! {<Notice tone=Tone::Good>{t.at("local_host.external_added")}</Notice>})}
    }
}

/// Begins a battle of all teams anew.
#[component]
fn Rematch() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let offers = use_offers();
    let ready = watched.of(|event| {
        let is_ready = |problem: &&crate::model::Target| {
            let jobs = event.jobs_of(&problem.problem_id);
            jobs.iter().any(|job| job.status == JobStatus::Complete)
        };
        let ready = event.problems.iter().filter(is_ready);
        ready
            .map(|problem| problem.problem_id.clone())
            .collect::<Vec<_>>()
    });
    let battle = Memo::new(move |_| {
        let is_shared = |id: &&String| {
            offers.catalog.with(|catalog| {
                let problem = catalog.as_ref().and_then(|catalog| catalog.find(id));
                problem.is_some_and(Problem::is_shared)
            })
        };
        let ready = ready.get();
        let battle = ready.iter().find(is_shared).cloned();
        battle.filter(|_| !watched.phase.get().is_over())
    });
    let asking = RwSignal::new(false);
    let begun = RwSignal::new(false);
    let begin = move |()| {
        asking.set(false);
        begun.set(false);
        let Some(battle) = battle.get_untracked() else {
            return;
        };
        let what = [
            "events",
            &watched.id(),
            "problems",
            &battle,
            "coordination",
            "reset",
        ];
        let call = Call::post(path(what)).json(json!({}));
        watched.make("rematch", call, super::plainly, move || begun.set(true));
    };
    let actions = move || {
        view! {
            <Button
                off=watched.off()
                busy=watched.is_busy("rematch")
                press=move |()| asking.set(true)
            >
                {t.at("event_detail.battle_restart")}
            </Button>
        }
    };
    let done = move || {
        begun.get().then(|| {
            view! {
                <Notice tone=Tone::Good>{t.at("event_detail.battle_restart_done")}</Notice>
            }
        })
    };
    move || {
        battle.with(Option::is_some).then(|| {
            view! {
                <Panel
                    title=t.at("event_detail.battle_restart_header")
                    about=t.at("event_detail.battle_restart_description")
                    actions=actions
                >
                    {done}
                    <Confirm
                        title=t.at("event_detail.battle_restart_confirm_header")
                        open=asking
                        action=t.at("event_detail.battle_restart_confirm")
                        off=watched.off()
                        act=begin
                    >
                        <p>{t.at("event_detail.battle_restart_confirm_body")}</p>
                    </Confirm>
                </Panel>
            }
        })
    }
}

/// What problems ask to reach on the internet, and what of it was granted.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Internet {
    available: bool,
    reason: Option<String>,
    problems: Vec<Asking>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asking {
    problem_id: String,
    name: String,
    requests: Vec<Request>,
    grant: Option<Grant>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Request {
    id: String,
    service: String,
    address: String,
    port: u16,
    purpose: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    request_ids: Vec<String>,
    granted_at: String,
}

type Chosen = RwSignal<BTreeMap<String, Vec<String>>>;

/// One problem, whose connections are granted one by one.
#[component]
fn Connections(internet: Source<Internet>, asking: Asking, chosen: Chosen) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let available = Memo::new(move |_| {
        let is_available = |internet: &Internet| internet.available;
        internet
            .value
            .with(|value| value.as_ref().is_some_and(is_available))
    });
    let off = Signal::derive(move || internet.off().get() || !available.get());
    let problem = StoredValue::new(asking.problem_id);
    let granted: Vec<String> = asking
        .grant
        .as_ref()
        .map(|grant| grant.request_ids.clone())
        .unwrap_or_default();
    // What is not saved yet is only chosen. Everything else is as the server says.
    let granted = StoredValue::new(granted);
    let selected = Memo::new(move |_| {
        let changed = chosen.with(|chosen| problem.with_value(|id| chosen.get(id).cloned()));
        changed.unwrap_or_else(|| granted.get_value())
    });
    let change = move |id: &str, on: bool| {
        let mut now = selected.get_untracked();
        now.retain(|other| other != id);
        if on {
            now.push(id.to_owned());
        }
        chosen.update(|chosen| drop(chosen.insert(problem.get_value(), now)));
    };
    let send = move |call: Call| {
        internet.attempt(async move {
            let answer = internet.console.tell(call).await;
            chosen.try_update(|chosen| chosen.remove(&problem.get_value()));
            answer
        });
    };
    let place = move || {
        path([
            "events",
            &watched.id(),
            "internet-access",
            &problem.get_value(),
        ])
    };
    let approve = move |()| {
        let wanted = json!({ "requestIds": selected.get_untracked() });
        send(Call::put(place()).json(wanted));
    };
    let revoke = move |()| send(Call::delete(place()));
    let request = move |request: Request| {
        let id = request.id;
        let mine = id.clone();
        let on = Signal::derive(move || selected.with(|selected| selected.contains(&mine)));
        let text = format!(
            "{} → {}:{} (TCP) — {}",
            request.service, request.address, request.port, request.purpose
        );
        view! {
            <Check on=on off_limits=off change=move |on| change(&id, on)>
                {text}
            </Check>
        }
    };
    let since = asking.grant.map(|grant| {
        let time = [("time", local(&grant.granted_at))];
        let text = t.fill("event_detail.internet_granted", time);
        view! { <p class="faint small">{text}</p> }
    });
    let is_granted = since.is_some();
    view! {
        <div class="card stack">
            <h3>{asking.name}</h3>
            {asking.requests.into_iter().map(request).collect_view()}
            {since}
            <div class="row">
                <Button
                    off=Signal::derive(move || {
                        off.get() || selected.with(Vec::is_empty)
                    })
                    press=approve
                >
                    {t.at("event_detail.internet_approve")}
                </Button>
                <Button
                    off=Signal::derive(move || internet.off().get() || !is_granted)
                    press=revoke
                >
                    {t.at("event_detail.internet_revoke")}
                </Button>
            </div>
        </div>
    }
}

#[component]
fn InternetAccess() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let id = watched.id();
    let internet = Source::<Internet>::new(watched.console, None, move || {
        Call::get(path(["events", &id, "internet-access"]))
    });
    let chosen: Chosen = RwSignal::new(BTreeMap::new());
    let reason = move || {
        let value = internet.value.get()?;
        (!value.available).then(|| {
            view! {
                <Notice
                    tone=Tone::Warning
                    title=t.at("event_detail.internet_unavailable")
                >
                    <p>{t.at("event_detail.internet_unavailable_body")}</p>
                    <p class="faint small">{value.reason}</p>
                </Notice>
            }
        })
    };
    let problems = move || {
        let problems = internet.value.get().map(|value| value.problems);
        let problem = |asking| {
            view! { <Connections internet=internet asking=asking chosen=chosen /> }
        };
        let problems = problems.unwrap_or_default();
        problems.into_iter().map(problem).collect_view()
    };
    let shown = Memo::new(move |_| {
        let asks = |internet: &Internet| !internet.problems.is_empty();
        internet.error().is_some()
            || internet
                .value
                .with(|value| value.as_ref().is_some_and(asks))
    });
    move || {
        shown.get().then(|| {
            view! {
                <Panel
                    title=t.at("event_detail.internet_title")
                    about=t.at("event_detail.internet_description")
                >
                    {internet.trouble()}
                    {reason}
                    {problems}
                </Panel>
            }
        })
    }
}

#[component]
pub fn EventProblems() -> impl IntoView {
    view! {
        <ProblemSet />
        <AddExternal />
        <Rematch />
        <InternetAccess />
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::tests::detail;
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::{catalog, problem};

    fn shown(runtime: &str, added: Value) -> String {
        let mut page = String::new();
        let runtime = json!({ "runtime": runtime });
        detail(added, |watched| {
            let offers = Offers::provide(watched.console);
            offers
                .catalog
                .set(Some(catalog(vec![problem("p1", runtime)])));
            page = view! { <EventProblems /> }.to_html();
        });
        page
    }

    #[test]
    fn a_renamed_catalog_entry_does_not_rename_an_existing_event_problem() {
        let page = shown(
            "docker",
            json!({
                "problems": [{"problemId":"p1", "name":"大会開始時の問題", "englishName":"Original challenge","bundledSimulator":"Go"}]
            }),
        );
        assert!(page.contains("大会開始時の問題"));
        assert!(!page.contains("Problem p1"));
        assert!(page.contains("TenkaCloudSimulator · Go"));
    }

    #[test]
    fn shows_how_far_each_problem_is() {
        let jobs = json!([
            { "jobId": "a", "teamId": "t1", "status": "FAILED" },
            { "jobId": "b", "teamId": "t2", "status": "PENDING" },
        ]);
        let page = shown("docker", json!({ "deploymentsByProblem": { "p1": jobs } }));
        assert!(page.contains("0 / 2 件") && page.contains("失敗 1") && page.contains("進行中 1"));
        assert!(page.contains("Problem p1"));
        let page = shown("docker", json!({ "deploymentsByProblem": {} }));
        assert!(page.contains("未デプロイ") && !page.contains("対戦のやり直し"));
    }

    #[test]
    fn only_a_battle_that_goes_on_begins_anew() {
        assert!(shown("coordination", json!({})).contains("対戦のやり直し"));
        assert!(!shown("coordination", json!({ "status": "ENDED" })).contains("対戦のやり直し"));
        assert!(!shown("docker", json!({})).contains("対戦のやり直し"));
    }

    #[test]
    fn grants_what_is_chosen() {
        detail(json!({}), |watched| {
            let internet = Source::<Internet>::new(watched.console, None, || Call::get("internet"));
            let asking = json!({
                "problemId": "p1", "name": "Mail", "grant": null,
                "requests": [{ "id": "r1", "service": "app", "address": "192.0.2.1", "port": 25, "purpose": "Send" }],
            });
            let asking: Asking = serde_json::from_value(asking).expect("an asking problem");
            let value = Internet {
                available: false,
                reason: None,
                problems: vec![asking.clone()],
            };
            internet.value.set(Some(value.clone()));
            let chosen = RwSignal::new(BTreeMap::from([("p1".into(), vec!["r1".into()])]));
            let page = || {
                let asking = asking.clone();
                view! { <Connections internet=internet asking=asking chosen=chosen /> }.to_html()
            };
            assert!(page().contains("app → 192.0.2.1:25 (TCP) — Send"));
            assert_eq!(page().matches(" disabled").count(), 3);
            internet.value.set(Some(Internet {
                available: true,
                ..value
            }));
            // Nothing was granted that could be taken back.
            assert_eq!(page().matches(" disabled").count(), 1);
        });
    }
}
