//! The teams of an event: how they get in, and their environments.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{
    Button, Cell, Columns, Confirm, Copy, Dialog, External, Fact, Field, Fold, Foot, Kind, Line,
    More, Notice, Panel, Row, Several, Snippet, Status, Table, Tone,
};

use super::{Watched, use_watched};
use crate::invitations::{Codes, HOURS, Invitation, Items, Member};
use crate::model::{Event, Job, JobStatus, Status as EventStatus, Team};
use crate::source::{RENEW, Source};

/// Before the event the way in is what comes next, and later in the way of other things.
fn comes_next(watched: Watched) -> bool {
    let status = watched.event.with_untracked(|event| event.status);
    matches!(
        status,
        EventStatus::Draft | EventStatus::Deploying | EventStatus::Ready
    )
}

/// What participants need, in the order in which they need it.
#[component]
fn Handout(team_keys: bool) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let portal = watched.console.config().portal;
    let open = comes_next(watched);
    let shown = portal.clone();
    let steps = match team_keys {
        true => [
            "event_detail.participants_step_1",
            "event_detail.participants_step_2",
        ],
        false => ["members.step_1", "members.step_2"],
    };
    let after = [
        "event_detail.participants_step_3",
        "event_detail.participants_step_4",
    ];
    let step = move |key| view! { <li>{t.at(key)}</li> };
    let steps = steps.into_iter().chain(after).map(step).collect_view();
    view! {
        <More title=t.at("event_detail.participants_header") look=Fold::Frame open=open>
            <Columns>
                <Fact label=t.at("event_detail.participants_portal_url")>
                    <div class="row">
                        <External to=portal.clone()>
                            <code>{shown}</code>
                        </External>
                        <Copy
                            text=Signal::stored(portal)
                            label=t.at("event_detail.participants_copy_aria")
                        />
                    </div>
                </Fact>
                <Fact label=t.at("event_detail.participants_steps_header")>
                    <ol class="small">{steps}</ol>
                </Fact>
            </Columns>
        </More>
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Stop,
    Restart,
    Teardown,
}

impl Operation {
    const ALL: [Self; 3] = [Self::Stop, Self::Restart, Self::Teardown];

    fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Teardown => "teardown",
        }
    }

    /// Whether it makes sense for an environment in this state.
    fn fits(self, event: EventStatus, job: &Job) -> bool {
        use {EventStatus as E, JobStatus as J};
        let is_settled = matches!(
            job.status,
            J::Complete | J::Failed | J::Stopped | J::Deleted
        );
        if job.operation.is_some() || !is_settled {
            return false;
        }
        match self {
            Self::Stop => {
                job.stop_supported
                    && job.status == J::Complete
                    && matches!(event, E::Deploying | E::Ready | E::Ended)
            }
            Self::Restart => matches!(event, E::Deploying | E::Ready),
            Self::Teardown => event != E::Archived && job.status != J::Deleted,
        }
    }

    fn call(self, event: &str, job: &str) -> Call {
        let place = ["events", event, "deployments", job];
        match self {
            Self::Teardown => Call::delete(path(place)),
            _ => Call::post(path([place[0], place[1], place[2], place[3], self.name()]))
                .json(json!({})),
        }
    }
}

fn find<'a>(event: &'a Event, id: &str) -> Option<(&'a String, &'a Job)> {
    let mut all = event.deployments_by_problem.iter();
    all.find_map(|(problem, jobs)| {
        let job = jobs.iter().find(|job| job.job_id == id)?;
        Some((problem, job))
    })
}

fn slug(event: &Event, team: &str) -> String {
    let found = event.teams.iter().find(|other| other.team_id == team);
    found.map_or(team, |found| &found.internal_slug).to_owned()
}

/// The environment that something is being done to, and what.
type Acting = RwSignal<Option<(String, Operation)>>;

/// One environment. Its parts change in place, so that a pressed button keeps the focus.
#[component]
fn Environment(
    id: String,
    acting: Acting,
    /// Asks before it goes.
    ask: Callback<String>,
) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let id = StoredValue::new(id);
    let job = watched.of(move |event| {
        let (_, job) = id.with_value(|id| find(event, id))?;
        Some(job.clone())
    });
    let status = watched.of(|event| event.status);
    let (team, problem) = watched.event.with_untracked(|event| {
        let found = id.with_value(|id| find(event, id));
        let (problem, job) = found
            .map(|(problem, job)| (problem.clone(), job.team_id.clone()))
            .unzip();
        (
            slug(event, &job.unwrap_or_default()),
            problem.unwrap_or_default(),
        )
    });
    let about = StoredValue::new(problem.clone());
    let state = move || {
        let job = job.get()?;
        let (text, tone, is_moving) = (job.says(), job.tone(), job.is_moving());
        let stack = job.console.clone().map(|stack| {
            view! {
                <span class="small">
                    <External to=stack>{t.text("local_host.stacks_open")}</External>
                </span>
            }
        });
        let place = job.diagnostic.map(|diagnostic| {
            let problem = about.get_value();
            let place = format!(
                "{} / {} / {problem}",
                diagnostic.reference, diagnostic.operation
            );
            view! {
                <span class="small">
                    <code>{place}</code>
                </span>
            }
        });
        let unstoppable = !job.stop_supported && job.status == JobStatus::Complete;
        Some(view! {
            <div class="stack xxs">
                <Status tone=tone moving=is_moving>
                    {t.text(&text)}
                </Status>
                {stack}
                {job.progress.map(|step| view! { <span class="faint small">{step}</span> })}
                {place}
                {job.error.map(|error| view! { <span class="bad small">{error}</span> })}
                {unstoppable
                    .then(|| {
                        let text = t.text("local_host.env_stop_unsupported");
                        view! { <span class="faint small">{text}</span> }
                    })}
            </div>
        })
    };
    let port = move || {
        let port = job.get().and_then(|job| job.gateway_port);
        match port {
            Some(port) => view! { <code>{port}</code> }.into_any(),
            None => "—".into_any(),
        }
    };
    let team = StoredValue::new(team);
    let button = move |operation: Operation| {
        let fits = Memo::new(move |_| {
            let status = status.get();
            job.with(|job| job.as_ref().is_some_and(|job| operation.fits(status, job)))
        });
        let busy = Signal::derive(move || {
            let mine = id.with_value(|id| Some((id.clone(), operation)));
            watched.is_busy("environment").get() && acting.with(|acting| *acting == mine)
        });
        let (text, label) = match operation {
            Operation::Stop => ("local_host.env_stop", "local_host.env_stop_aria"),
            Operation::Restart => ("local_host.env_restart", "local_host.env_restart_aria"),
            Operation::Teardown => ("local_host.env_teardown", "local_host.env_teardown_aria"),
        };
        let label = Signal::derive(move || t.fill(label, [("team", team.get_value())]));
        let press = move |()| match operation {
            Operation::Teardown => ask.run(id.get_value()),
            _ => operate(watched, acting, id.get_value(), operation),
        };
        view! {
            <Button
                off=Signal::derive(move || watched.off().get() || !fits.get())
                busy=busy
                label=label
                press=press
            >
                {t.at(text)}
            </Button>
        }
    };
    view! {
        <Row>
            <Cell>{team.get_value()}</Cell>
            <Cell>
                <code>{problem}</code>
            </Cell>
            <Cell>{state}</Cell>
            <Cell>{port}</Cell>
            <Cell>
                <div class="row">{Operation::ALL.map(button).collect_view()}</div>
            </Cell>
        </Row>
    }
}

fn operate(watched: super::Watched, acting: Acting, id: String, operation: Operation) {
    let call = operation.call(&watched.id(), &id);
    let team = watched.event.with_untracked(|event| {
        let found = find(event, &id).map(|(_, job)| job.team_id.clone());
        slug(event, &found.unwrap_or_default())
    });
    acting.set(Some((id, operation)));
    let why = move |t: tenkacloud_ui::i18n::T, failure: &tenkacloud_ui::http::Failure| {
        let about = [("team", team), ("reason", failure.to_string())];
        t.fill("local_host.env_operation_failed", about)
    };
    watched.make("environment", call, why, || ());
}

#[component]
fn EnvironmentList() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let ids = watched.of(|event| {
        let ids = event.jobs().map(|job| job.job_id.clone());
        ids.collect::<Vec<_>>()
    });
    let acting: Acting = RwSignal::new(None);
    let asked = RwSignal::new(String::new());
    let asking = RwSignal::new(false);
    let ask = Callback::new(move |id| {
        asked.set(id);
        asking.set(true);
    });
    let title = Signal::derive(move || {
        let team = watched.event.with_untracked(|event| {
            let team = asked.with(|id| find(event, id).map(|(_, job)| job.team_id.clone()));
            slug(event, &team.unwrap_or_default())
        });
        t.fill("local_host.env_teardown_confirm_header", [("team", team)])
    });
    let remove = move |()| {
        asking.set(false);
        operate(watched, acting, asked.get_untracked(), Operation::Teardown);
    };
    let heads = [
        "local_host.env_col_team",
        "local_host.env_col_problem",
        "local_host.env_col_status",
        "local_host.env_col_gateway",
        "local_host.env_col_actions",
    ];
    let rows = move || {
        view! {
            <For
                each=move || ids.get()
                key=String::clone
                children=move |id| view! { <Environment id=id acting=acting ask=ask /> }
            />
        }
    };
    let is_empty = Memo::new(move |_| ids.with(Vec::is_empty));
    let table = move || {
        let none = is_empty
            .get()
            .then(|| t.text("local_host.env_empty").into_any());
        let heads = heads.map(|key| t.text(key)).to_vec();
        view! { <Table heads=heads rows=rows none=none /> }
    };
    view! {
        <Panel title=t.at("local_host.env_header") about=t.at("local_host.env_description")>
            {table}
            <p class="faint small">{t.at("local_host.env_rules")}</p>
        </Panel>
        <Confirm
            title=title
            open=asking
            action=t.at("local_host.env_teardown")
            off=watched.off()
            act=remove
        >
            <p>{t.at("local_host.env_teardown_confirm_body")}</p>
        </Confirm>
    }
}

/// The participants of an organization, who sign in as themselves.
#[component]
fn Participants() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let console = watched.console;
    let event = StoredValue::new(watched.id());
    let members = Source::<Items<Member>>::new(console, Some(RENEW), || Call::get("members"));
    let invitations =
        Source::<Items<Invitation>>::new(console, Some(RENEW), || Call::get("invitations"));
    let team_of = move |member: &Member| {
        let mut teams = member.teams.iter();
        let seat = teams.find(|seat| event.with_value(|event| seat.event_id == *event))?;
        Some(seat.team_name.as_ref().unwrap_or(&seat.team_id).clone())
    };
    let playing = Memo::new(move |_| {
        let members = members.value.get().map(|members| members.items);
        let plays = |member: Member| {
            let team = team_of(&member).filter(|_| member.enabled)?;
            Some((member, team))
        };
        let members = members.unwrap_or_default().into_iter();
        members.filter_map(plays).collect::<Vec<_>>()
    });
    let open = move || {
        let is_open = |item: &&Invitation| {
            let is_ours = event.with_value(|event| item.event_id.as_ref() == Some(event));
            is_ours && item.is_open()
        };
        let count = |items: &Items<Invitation>| items.items.iter().filter(is_open).count();
        let count = invitations.value.with(|items| items.as_ref().map(count));
        count.map(|count| t.fill("members.open_count", [("count", count.to_string())]))
    };
    let title = Signal::derive(move || {
        let count = playing.with(Vec::len).to_string();
        t.fill("members.participants_header", [("count", count)])
    });
    let teams = watched.of(|event| {
        let team = |team: &Team| {
            let name = team.name().to_owned();
            (team.team_id.clone(), name, String::new())
        };
        event.teams.iter().map(team).collect::<Vec<_>>()
    });
    let chosen = RwSignal::new(Vec::<String>::new());
    let each = RwSignal::new("1".to_owned());
    let label = RwSignal::new(String::new());
    let count = move || {
        let count = each.with(|each| each.trim().parse::<u32>().ok());
        count.filter(|count| (1..=50).contains(count))
    };
    let wrong = move || {
        count()
            .is_none()
            .then(|| t.text("members.per_team_invalid"))
    };
    let created = RwSignal::new(Vec::new());
    let create = move |()| {
        let mut request = json!({
            "eventId": event.get_value(), "perTeam": untrack(count), "hours": HOURS,
        });
        let chosen = chosen.get_untracked();
        if !chosen.is_empty() {
            request["teamIds"] = chosen.into();
        }
        let label = label.get_untracked();
        if !label.trim().is_empty() {
            request["label"] = label.trim().into();
        }
        members.attempt(async move {
            let call = Call::post("invitations").json(request);
            let answer = console.send::<Items<Invitation>>(call).await?;
            created.try_set(answer.items);
            invitations.renew().await;
            Ok(())
        });
    };
    let leaving = RwSignal::new(None::<Member>);
    let asking = RwSignal::new(false);
    let question = move || {
        let name = leaving.with(|member| member.as_ref().map(|member| member.name().to_owned()));
        let name = [("name", name.unwrap_or_default())];
        t.fill("members.show_out_confirm", name)
    };
    let show_out = move |()| {
        asking.set(false);
        if let Some(member) = leaving.get_untracked() {
            members.make(member.show_out());
        }
    };
    let row = move |(member, team): (Member, String)| {
        let name = match &member.label {
            Some(label) => label.clone().into_any(),
            None => {
                let short: String = member.member_id.chars().take(8).collect();
                view! { <code>{short}</code> }.into_any()
            }
        };
        // Organizers are shown out where all members are managed.
        let organizes = member.role.is_some();
        let ask = move |()| {
            leaving.set(Some(member.clone()));
            asking.set(true);
        };
        view! {
            <Row>
                <Cell>{name}</Cell>
                <Cell>{team}</Cell>
                <Cell>
                    <Button
                        off=Signal::derive(move || members.off().get() || organizes)
                        press=ask
                    >
                        {t.at("members.show_out")}
                    </Button>
                </Cell>
            </Row>
        }
    };
    let list = move || {
        if playing.with(Vec::is_empty) {
            let none = t.text("members.participants_empty");
            return view! { <p class="faint">{none}</p> }.into_any();
        }
        let heads = [
            "members.col_member",
            "members.col_team",
            "members.col_action",
        ];
        let rows = move || playing.get().into_iter().map(row).collect_view();
        view! { <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows /> }.into_any()
    };
    let off = move || members.off().get() || count().is_none() || teams.with(Vec::is_empty);
    view! {
        <Panel title=title about=t.at("members.participants_description")>
            {members.trouble()}
            {invitations.trouble()}
            <div class="fields">
                <Field label=t.at("members.teams_label") group=true>
                    <Several options=teams chosen=chosen empty=t.at("members.teams_all") />
                </Field>
                <Field label=t.at("members.per_team_label") wrong=Signal::derive(wrong)>
                    <Line
                        text=each
                        kind="number"
                        wrong=Signal::derive(move || count().is_none())
                    />
                </Field>
                <Field label=t.at("members.label_label")>
                    <Line text=label example=t.text("members.label_example") />
                </Field>
            </div>
            <div class="row">
                <Button
                    kind=Kind::Primary
                    off=Signal::derive(off)
                    busy=members.busy
                    press=create
                >
                    {t.at("members.create_invitations")}
                </Button>
            </div>
            <Codes invitations=created address=console.config().portal />
            <p class="faint">{open}</p>
            {list}
        </Panel>
        <Confirm
            title=t.at("members.show_out")
            open=asking
            action=t.at("members.show_out")
            off=members.off()
            act=show_out
        >
            <p>{question}</p>
        </Confirm>
    }
}

/// The keys that took the place of the old ones.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rotated {
    team_login_key: String,
    agent_key: Option<String>,
}

/// Gives one team new keys.
#[component]
fn Rotation(team: RwSignal<Option<Team>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let given = RwSignal::new(None::<Rotated>);
    let open = Signal::derive(move || team.with(Option::is_some));
    let busy = watched.is_busy("rotate");
    let close = move |()| {
        if !busy.get_untracked() {
            team.set(None);
            given.set(None);
            watched.failed.set(None);
        }
    };
    let rotate = move |()| {
        let Some(team) = team.get_untracked() else {
            return;
        };
        let event = watched.id();
        let place = path(["events", &event, "teams", &team.team_id, "rotate-login-key"]);
        spawn_local(async move {
            let call = Call::post(place).json(json!({}));
            match watched.change::<Rotated>("rotate", call).await {
                Ok(rotated) => drop(given.try_set(Some(rotated))),
                Err(failure) => drop(watched.failed.try_set(Some(failure.to_string()))),
            }
        });
    };
    let title = Signal::derive(move || {
        let slug = team.with(|team| team.as_ref().map(|team| team.internal_slug.clone()));
        let slug = [("slug", slug.unwrap_or_default())];
        t.fill("event_detail.rotate_key_header", slug)
    });
    let failed = move || {
        let failed = watched.failed.get()?;
        Some(view! { <Notice tone=Tone::Bad>{failed}</Notice> })
    };
    let has_agent = move || {
        let has_agent = |team: &Team| matches!(team.division.as_deref(), Some("pair" | "ai"));
        team.with(|team| team.as_ref().is_some_and(has_agent))
    };
    let body = move || match given.get() {
        Some(keys) => {
            let agent = keys.agent_key.map(|key| {
                view! {
                    <Notice tone=Tone::Info title=t.at("divisions.agent_key")>
                        {t.at("divisions.agent_keys_description")}
                    </Notice>
                    <Snippet text=key />
                }
            });
            view! {
                <Notice
                    tone=Tone::Good
                    title=t.at("event_detail.rotate_key_success_header")
                >
                    {t.at("event_detail.rotate_key_success_body")}
                </Notice>
                <Snippet text=keys.team_login_key />
                {agent}
                <Foot>
                    <Button press=close>{t.at("event_detail.rotate_key_done")}</Button>
                </Foot>
            }
            .into_any()
        }
        None => view! {
            <Notice tone=Tone::Warning title=t.at("event_detail.rotate_key_warning_header")>
                <p>{t.at("event_detail.rotate_key_warning_body")}</p>
                {move || {
                    has_agent().then(|| view! { <p>{t.at("divisions.rotate_both")}</p> })
                }}
            </Notice>
            <Foot>
                <Button press=close off=busy>
                    {t.at("event_detail.modal_cancel")}
                </Button>
                <Button kind=Kind::Primary off=watched.off() busy=busy press=rotate>
                    {t.at("event_detail.rotate_key_confirm")}
                </Button>
            </Foot>
        }
        .into_any(),
    };
    view! {
        <Dialog title=title open=open close=close>
            {failed}
            {body}
        </Dialog>
    }
}

#[component]
fn TeamList(team_keys: bool) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let teams = watched.of(|event| event.teams.clone());
    let divided = watched.of(|event| event.divisions.is_some());
    let turning = RwSignal::new(None::<Team>);
    let title = Signal::derive(move || {
        let count = [("count", teams.with(Vec::len).to_string())];
        t.fill("event_detail.teams_header", count)
    });
    let about = match team_keys {
        true => "event_detail.teams_description",
        false => "members.teams_description",
    };
    let key = move |key: Option<String>, label: &'static str| match key {
        Some(key) => view! { <Copy text=Signal::stored(key) label=t.at(label) /> }.into_any(),
        None => {
            let none = t.text("event_detail.teams_col_login_key_unavailable");
            view! { <span class="faint small">{none}</span> }.into_any()
        }
    };
    let faint = move |text: &str| {
        let text = t.text(text);
        view! { <span class="faint small">{text}</span> }.into_any()
    };
    let row = move |team: Team| {
        let mine = team.clone();
        let division = divided.get().then(|| {
            let name = team.division.as_ref();
            let name = name.map(|name| t.text(&format!("divisions.name_{name}")));
            view! { <Cell>{name}</Cell> }
        });
        let login = team_keys.then(|| {
            let key = key(team.team_login_key, "event_detail.teams_col_login_key_copy");
            view! { <Cell>{key}</Cell> }
        });
        let agent = divided.get().then(|| {
            let key = match team.division.as_deref() {
                Some("human") => t.text("divisions.agent_key_none").into_any(),
                _ => key(team.agent_key, "divisions.agent_key_copy"),
            };
            view! { <Cell>{key}</Cell> }
        });
        let access = (team_keys || divided.get()).then(|| {
            let turn = move |()| {
                watched.failed.set(None);
                turning.set(Some(mine.clone()));
            };
            let turn = match watched.console.may_change() {
                true => view! {
                    <Button off=watched.off() press=turn>
                        {t.at("event_detail.rotate_key_action")}
                    </Button>
                }
                .into_any(),
                false => faint("event_detail.rotate_key_admin_only"),
            };
            view! { <Cell>{turn}</Cell> }
        });
        let name = match team.display_name.filter(|name| !name.is_empty()) {
            Some(name) => name.into_any(),
            None => faint("event_detail.teams_col_display_name_unset"),
        };
        view! {
            <Row>
                <Cell>
                    <code>{team.internal_slug}</code>
                </Cell>
                <Cell>{name}</Cell>
                {division}
                {login}
                {agent}
                {access}
            </Row>
        }
    };
    let table = move || {
        if teams.with(Vec::is_empty) {
            return view! { <p class="faint">{t.text("event_detail.teams_empty")}</p> }.into_any();
        }
        let heads = [
            (true, "event_detail.teams_col_slug"),
            (true, "event_detail.teams_col_display_name"),
            (divided.get(), "divisions.col_division"),
            (team_keys, "event_detail.teams_col_login_key"),
            (divided.get(), "divisions.agent_key"),
            (team_keys || divided.get(), "event_detail.teams_col_access"),
        ];
        let heads = heads.into_iter().filter(|(shown, _)| *shown);
        let heads = heads.map(|(_, key)| t.text(key)).collect();
        let rows = move || teams.get().into_iter().map(row).collect_view();
        view! { <Table heads=heads rows=rows /> }.into_any()
    };
    view! {
        <More title=title about=t.at(about) look=Fold::Frame open=comes_next(watched)>
            {table}
        </More>
        <Rotation team=turning />
    }
}

#[component]
fn Inspect() -> impl IntoView {
    let watched = use_watched();
    let config = watched.console.config();
    let t = use_t();
    move || {
        if config.organizations || config.in_page || !watched.console.team_keys() {
            return None;
        }
        let key = watched.event.with(|event| {
            event
                .teams
                .iter()
                .find_map(|team| team.team_login_key.clone())
        })?;
        let portal = config.portal.clone();
        let show = move |()| {
            let encoded = tenkacloud_core::js::encode_uri_component(&key);
            tenkacloud_ui::browser::open_apart(&format!("{portal}/login#inspect={encoded}"));
        };
        Some(view! {<Button press=show>{t.at("room.inspect")}</Button>})
    }
}

#[component]
pub fn Teams() -> impl IntoView {
    let console = use_watched().console;
    let team_keys = console.team_keys();
    // Only who may invite is told who was.
    let invited = console.config().organizations && !team_keys && console.may_change();
    let watched = use_watched();
    let t = use_t();
    let router = tenkacloud_ui::router::use_router();
    if crate::entrance::available(console)
        && watched.event.with_untracked(|e| {
            (e.teams.len() > 1 || e.shared_entrance)
                && e.scoring_authority.is_none()
                && (e.starts_at.is_none() || e.shared_entrance)
        })
    {
        return view!{
        {move||(!watched.phase.get().is_over() && !(watched.phase.get()==crate::model::Phase::Ready && watched.event.with(|e|e.shared_entrance))).then(||view!{
        <Button off=console.read_only() press=move|()|router.go(&format!("/events/{}/invite",watched.id()))>{t.at("event_create.invite_people")}</Button>
        })}
        {invited.then(|| view!{<More title=t.at("members.invite_next_header")><Participants/></More>})}
        <Inspect/>
        <EnvironmentList/>
        <More title=t.at("event_create.access_details")><TeamList team_keys=team_keys/></More>
     }.into_any();
    }
    view! {
        <Inspect/>
        <Handout team_keys=team_keys />
        <EnvironmentList />
        {invited.then(|| view! { <Participants /> })}
        <TeamList team_keys=team_keys />
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::super::tests::detail;
    use serde_json::Value;

    use super::*;
    use crate::testing::event;

    fn job(added: Value) -> Value {
        crate::testing::with(
            json!({ "jobId": "j1", "teamId": "t1", "status": "COMPLETE" }),
            added,
        )
    }

    fn fitting(status: &str, added: Value) -> Vec<&'static str> {
        let event = event(json!({
            "status": status, "deploymentsByProblem": { "p1": [job(added)] },
        }));
        let (_, job) = find(&event, "j1").expect("the environment");
        let fits = Operation::ALL
            .into_iter()
            .filter(|it| it.fits(event.status, job));
        fits.map(Operation::name).collect()
    }

    #[test]
    fn offers_what_fits_the_environment() {
        assert_eq!(fitting("READY", json!({})), ["stop", "restart", "teardown"]);
        assert_eq!(fitting("ENDED", json!({})), ["stop", "teardown"]);
        assert_eq!(fitting("TEARDOWN", json!({})), ["teardown"]);
        assert!(fitting("ARCHIVED", json!({})).is_empty());
        assert!(fitting("READY", json!({ "status": "IN_PROGRESS" })).is_empty());
        assert!(fitting("READY", json!({ "operation": "stop" })).is_empty());
        let steady = json!({ "stopSupported": false });
        assert_eq!(fitting("READY", steady), ["restart", "teardown"]);
        let gone = json!({ "status": "DELETED" });
        assert_eq!(fitting("READY", gone), ["restart"]);
    }

    #[test]
    fn shows_every_environment_and_what_went_wrong() {
        let failed = job(json!({
            "status": "FAILED", "error": "no space left", "gatewayPort": 5201,
            "diagnostic": { "reference": "ab12", "operation": "start" },
        }));
        detail(
            json!({ "deploymentsByProblem": { "p1": [failed] } }),
            |_| {
                let page = view! { <EnvironmentList /> }.to_html();
                assert!(page.contains("失敗") && page.contains("no space left"));
                assert!(page.contains("ab12 / start / p1") && page.contains("5201"));
            },
        );
        detail(json!({ "deploymentsByProblem": {} }), |_| {
            let page = view! { <EnvironmentList /> }.to_html();
            assert!(page.contains("まだ問題環境がありません"));
        });
    }

    #[test]
    fn agents_have_keys_of_their_own() {
        let teams = json!([
            { "teamId": "t1", "internalSlug": "red", "teamLoginKey": "k1", "division": "pair", "agentKey": "a1" },
            { "teamId": "t2", "internalSlug": "blue", "division": "human", "displayName": "Blue" },
        ]);
        detail(json!({ "teams": teams.clone() }), |_| {
            let page = view! { <TeamList team_keys=true /> }.to_html();
            assert!(page.contains("Blue") && page.contains("(未設定)"));
            // The server does not show an old key again.
            assert!(page.contains("キーを再発行してください") && !page.contains("部門"));
        });
        let divided = json!({
            "teams": teams, "divisions": { "agentModel": "m", "agentBudget": "b" },
        });
        detail(divided, |_| {
            let page = view! { <TeamList team_keys=true /> }.to_html();
            assert!(page.contains("AIエージェント用キーをコピー") && page.contains("人間オンリー"));
        });
    }

    #[test]
    fn participants_of_an_organization_are_invited() {
        crate::testing::screen_of(
            |config| config.organizations = true,
            |shown| {
                super::super::tests::watch(&shown, json!({}));
                let page = view! { <Participants /> }.to_html();
                assert!(page.contains("参加者（0）") && page.contains("チームごとの招待数"));
                // Nothing is claimed before the server answered.
                assert!(!page.contains("未使用の招待"));
                assert!(
                    view! { <Handout team_keys=false /> }
                        .to_html()
                        .contains("招待リンク")
                );
            },
        );
    }
}
