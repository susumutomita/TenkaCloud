//! Problems that stay closed until another one is solved.

use std::collections::BTreeMap;

use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, Cell, Choice, Confirm, Field, Kind, Line, Loading, Notice, Pairs, Panel, Radios, Row,
    Several, Table, Toggle, Tone,
};

use super::use_watched;
use crate::catalog::use_offers;
use crate::model::{Event, Gate, Team};
use crate::source::Source;

const FEATURE: &str = "challengePrerequisiteGate";
const MOST: u32 = 100_000;

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Features {
    flags: BTreeMap<String, bool>,
}

/// What is different for one team. Nothing chosen: like all others.
#[derive(Clone, Debug, Default, PartialEq)]
struct Exception {
    /// `inherit`, `required` or `off`.
    policy: String,
    bonus: String,
}

impl Exception {
    fn new() -> Self {
        Self {
            policy: "inherit".into(),
            bonus: String::new(),
        }
    }
}

/// What somebody filled in, not saved yet.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    gate: String,
    targets: Vec<String>,
    policy: String,
    bonus: String,
    exceptions: BTreeMap<String, Exception>,
}

/// No points are not worth writing down.
fn written(bonus: Option<i64>) -> String {
    let bonus = bonus.filter(|bonus| *bonus > 0);
    bonus.map(|bonus| bonus.to_string()).unwrap_or_default()
}

/// The points of a field, none if it is empty.
fn points(text: &str) -> Option<u32> {
    match text.trim() {
        "" => Some(0),
        text => text.parse().ok().filter(|points| *points <= MOST),
    }
}

impl Draft {
    fn of(saved: Option<&Gate>) -> Self {
        let saved = saved.cloned().unwrap_or_else(|| Gate {
            default_policy: "required".into(),
            ..Gate::default()
        });
        let exception = |(team, other): (String, crate::model::GateOverride)| {
            let policy = other.policy.unwrap_or_else(|| "inherit".into());
            let bonus = written(other.completion_bonus);
            (team, Exception { policy, bonus })
        };
        Self {
            gate: saved.gate_problem_id,
            targets: saved.unlock_target_ids,
            policy: saved.default_policy,
            bonus: written(saved.completion_bonus),
            exceptions: saved.team_overrides.into_iter().map(exception).collect(),
        }
    }

    fn exception(&self, team: &str) -> Exception {
        let exception = self.exceptions.get(team).cloned();
        exception.unwrap_or_else(Exception::new)
    }

    /// The problem that opens the others cannot be one of them.
    fn choose(&mut self, gate: String) {
        self.targets.retain(|target| *target != gate);
        self.gate = gate;
    }

    /// What is sent to the server, or the reason why it cannot be.
    fn body(&self, teams: &[Team]) -> Result<Value, &'static str> {
        const TOO_MANY: &str = "gate.error_bonus_range";
        if self.gate.is_empty() {
            return Err("gate.error_gate_required");
        }
        if self.targets.is_empty() {
            return Err("gate.error_no_targets");
        }
        let mut exceptions = Map::new();
        // Teams that are gone do not matter.
        for team in teams {
            let given = self.exception(&team.team_id);
            let mut exception = Map::new();
            if given.policy != "inherit" {
                exception.insert("policy".into(), given.policy.into());
            }
            let bonus = points(&given.bonus).ok_or(TOO_MANY)?;
            if bonus > 0 {
                exception.insert("completionBonus".into(), bonus.into());
            }
            if !exception.is_empty() {
                exceptions.insert(team.team_id.clone(), exception.into());
            }
        }
        let mut body = json!({
            "gateProblemId": self.gate,
            "unlockTargetIds": self.targets,
            "defaultPolicy": self.policy,
        });
        let bonus = points(&self.bonus).ok_or(TOO_MANY)?;
        if bonus > 0 {
            body["completionBonus"] = bonus.into();
        }
        if !exceptions.is_empty() {
            body["teamOverrides"] = exceptions.into();
        }
        Ok(body)
    }
}

fn why_not_saved(t: T, failure: &Failure) -> String {
    match (failure.status(), failure.reason()) {
        (409, Some("feature_disabled")) => t.text("gate.error_feature_disabled"),
        (400, _) => {
            let known = [
                "gate_problem_not_in_event",
                "unlock_target_not_in_event",
                "unknown_override_team",
            ];
            let said = failure.detail("message").and_then(Value::as_str);
            let known = known.into_iter().find(|known| said == Some(known));
            match known {
                Some(known) => t.text(&format!("gate.error_reason_{known}")),
                None => failure.to_string(),
            }
        }
        _ => failure.to_string(),
    }
}

/// What is saved, for an organizer who cannot change it now.
#[component]
fn Saved(gate: Gate) -> impl IntoView {
    let t = use_t();
    let code = |text: String| view! { <code>{text}</code> }.into_any();
    let exceptions = [("count", gate.team_overrides.len().to_string())];
    let exceptions = t.fill("gate.stored_overrides_count", exceptions);
    let items = vec![
        (
            t.text("gate.gate_problem_label"),
            code(gate.gate_problem_id),
        ),
        (
            t.text("gate.unlock_targets_label"),
            code(gate.unlock_target_ids.join(", ")),
        ),
        (
            t.text("gate.default_policy_label"),
            code(gate.default_policy),
        ),
        (t.text("gate.overrides_header"), exceptions.into_any()),
    ];
    view! {
        <h3>{t.at("gate.stored_readonly_header")}</h3>
        <Pairs items=items />
    }
}

#[component]
fn TeamException(team: Team, draft: RwSignal<Draft>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let id = StoredValue::new(team.team_id.clone());
    let given = Memo::new(move |_| draft.with(|draft| id.with_value(|id| draft.exception(id))));
    let policies = Signal::derive(move || {
        let policy = |policy: &str| (policy.to_owned(), t.text(&format!("gate.policy_{policy}")));
        ["inherit", "required", "off"].map(policy).to_vec()
    });
    let change = move |with: &dyn Fn(&mut Exception)| {
        draft.update(|draft| {
            let mut given = id.with_value(|id| draft.exception(id));
            with(&mut given);
            draft.exceptions.insert(id.get_value(), given);
        });
    };
    let bonus = RwSignal::new(given.with_untracked(|given| given.bonus.clone()));
    // Without points of its own, a team gets those of the event.
    let example = move || {
        let common = draft.with(|draft| draft.bonus.trim().to_owned());
        if common.is_empty() {
            t.text("gate.bonus_placeholder")
        } else {
            common
        }
    };
    let name = team.name().to_owned();
    let label = format!("{name}: {}", t.text("gate.bonus_placeholder"));
    let shown = name.clone();
    view! {
        <Row>
            <Cell>{shown}</Cell>
            <Cell>
                <Choice
                    options=policies
                    chosen=Signal::derive(move || given.get().policy)
                    choose=move |policy: String| change(&|given| given.policy = policy.clone())
                    label=name
                    off=watched.off()
                />
            </Cell>
            <Cell>
                <Line
                    text=bonus
                    kind="number"
                    label=label
                    example=Signal::derive(example)
                    off=watched.off()
                    wrong=Signal::derive(move || points(&given.get().bonus).is_none())
                    change=move |bonus: String| change(&|given| given.bonus = bonus.clone())
                />
            </Cell>
        </Row>
    }
}

/// Changes the gate. What is typed stays until somebody else saves something different.
#[component]
fn Editor(saved: Option<Gate>, done: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let offers = use_offers();
    let is_saved = saved.is_some();
    let draft = RwSignal::new(Draft::of(saved.as_ref()));
    let problems = watched.of(move |event: &Event| {
        let ids = event
            .problems
            .iter()
            .map(|problem| (problem.problem_id.clone(), offers.event_name(t, problem)));
        ids.collect::<Vec<_>>()
    });
    let teams = watched.of(|event| event.teams.clone());
    let named = move |(id, name): (String, String)| {
        if name == id {
            (id.clone(), id)
        } else {
            (id.clone(), format!("{name} ({id})"))
        }
    };
    let gates = Signal::derive(move || problems.get().into_iter().map(named).collect());
    let targets = Signal::derive(move || {
        let gate = draft.with(|draft| draft.gate.clone());
        let others = problems.get().into_iter().filter(|(id, _)| *id != gate);
        let option = |id| {
            let (id, name) = named(id);
            (id, name, String::new())
        };
        others.map(option).collect()
    });
    let closed = RwSignal::new(draft.with_untracked(|draft| draft.targets.clone()));
    Effect::new(move || {
        let closed = closed.get();
        if draft.with_untracked(|draft| draft.targets != closed) {
            draft.update(|draft| draft.targets = closed);
        }
    });
    let choose = move |gate: String| {
        draft.update(|draft| draft.choose(gate));
        closed.set(draft.with_untracked(|draft| draft.targets.clone()));
    };
    let policies = Signal::derive(move || {
        let policy = |policy: &str| {
            let text = t.text(&format!("gate.policy_{policy}"));
            (policy.to_owned(), text, String::new())
        };
        ["required", "off"].map(policy).to_vec()
    });
    let bonus = RwSignal::new(draft.with_untracked(|draft| draft.bonus.clone()));
    let body = Memo::new(move |_| draft.with(|draft| teams.with(|teams| draft.body(teams))));
    let save = move |()| {
        let Ok(body) = body.get_untracked() else {
            return;
        };
        let call = watched.call(Call::put, "progression-gate").json(body);
        done.set(false);
        watched.make("gate", call, why_not_saved, move || {
            done.try_set(true);
        });
    };
    let removing = RwSignal::new(false);
    let remove = move |()| {
        removing.set(false);
        done.set(false);
        let call = watched.call(Call::delete, "progression-gate");
        watched.make("gate-removal", call, super::plainly, || ());
    };
    let exceptions = move || {
        if teams.with(Vec::is_empty) {
            let none = t.text("gate.overrides_empty");
            return view! { <p class="faint small">{none}</p> }.into_any();
        }
        let row = move |team| view! { <TeamException team=team draft=draft /> };
        let rows = move || teams.get().into_iter().map(row).collect_view();
        let heads = [
            "event_create.login_keys_team",
            "gate.default_policy_label",
            "gate.bonus_placeholder",
        ];
        view! { <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows /> }.into_any()
    };
    let wrong = move || {
        let wrong = body.with(|body| body.as_ref().err().copied())?;
        Some(view! { <p class="bad small">{t.text(wrong)}</p> })
    };
    let removal = is_saved.then(|| {
        view! {
            <Button
                off=watched.off()
                busy=watched.is_busy("gate-removal")
                press=move |()| removing.set(true)
            >
                {t.at("gate.remove_button")}
            </Button>
        }
    });
    view! {
        <Field label=t.at("gate.gate_problem_label")>
            <Choice
                options=gates
                chosen=Signal::derive(move || draft.with(|draft| draft.gate.clone()))
                choose=choose
                empty=t.at("gate.gate_problem_placeholder")
                off=watched.off()
            />
        </Field>
        <Field label=t.at("gate.unlock_targets_label") group=true>
            <Several
                options=targets
                chosen=closed
                empty=t.at("gate.unlock_targets_placeholder")
            />
        </Field>
        <Field label=t.at("gate.default_policy_label") group=true>
            <Radios
                name="policy"
                options=policies
                chosen=Signal::derive(move || draft.with(|draft| draft.policy.clone()))
                choose=move |policy| draft.update(|draft| draft.policy = policy)
                off=watched.off()
            />
        </Field>
        <Field
            label=t.at("gate.default_bonus_label")
            about=t.at("gate.default_bonus_description")
        >
            <Line
                text=bonus
                kind="number"
                example=t.at("gate.default_bonus_placeholder")
                off=watched.off()
                wrong=Signal::derive(move || draft.with(|draft| points(&draft.bonus).is_none()))
                change=move |bonus| draft.update(|draft| draft.bonus = bonus)
            />
        </Field>
        <h3>{t.at("gate.overrides_header")}</h3>
        <p class="faint">{t.at("gate.overrides_description")}</p>
        {exceptions}
        {wrong}
        <div class="row">
            <Button
                kind=Kind::Primary
                off=Signal::derive(move || {
                    watched.off().get() || body.with(Result::is_err)
                })
                busy=watched.is_busy("gate")
                press=save
            >
                {t.at("gate.save_button")}
            </Button>
            {removal}
        </div>
        <Confirm
            title=t.at("gate.modal_remove_header")
            open=removing
            action=t.at("gate.modal_remove_confirm")
            off=watched.off()
            act=remove
        >
            <p>{t.at("gate.modal_remove_body")}</p>
        </Confirm>
    }
}

#[component]
pub fn Progression() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let console = watched.console;
    let features = Source::<Features>::new(console, None, || Call::get("feature-flags"));
    let enabled = Memo::new(move |_| {
        let is_on = |features: &Features| features.flags.get(FEATURE) == Some(&true);
        features.value.with(|features| features.as_ref().map(is_on))
    });
    let broken = watched.of(|event| event.progression_gate_error.is_some());
    let saved = watched.of(|event| event.progression_gate.clone());
    let done = RwSignal::new(false);
    let toggle = move |on: bool| {
        let change = json!({ "key": FEATURE, "enabled": on });
        features.make(Call::put("feature-flags").json(change));
    };
    let content = move || {
        let Some(enabled) = enabled.get() else {
            let is_loading = features.error().is_none();
            return is_loading.then(|| view! { <Loading /> }).into_any();
        };
        if enabled {
            return view! { <Editor saved=saved.get() done=done /> }.into_any();
        }
        let saved = saved.get().map(|gate| view! { <Saved gate=gate /> });
        view! {
            <Notice tone=Tone::Info title=t.at("gate.disabled_alert_header")>
                {t.at("gate.disabled_alert_body")}
            </Notice>
            {saved}
        }
        .into_any()
    };
    let is_known = Memo::new(move |_| enabled.with(Option::is_some));
    let switch = move || {
        is_known.get().then(|| {
            view! {
                <Toggle
                    on=Signal::derive(move || enabled.get() == Some(true))
                    change=toggle
                    off_limits=Signal::derive(move || {
                        !console.is_owner() || features.busy.get()
                    })
                >
                    {t.at("gate.feature_toggle_label")}
                </Toggle>
            }
        })
    };
    view! {
        <Panel title=t.at("gate.header") about=t.at("gate.description")>
            {move || {
                broken
                    .get()
                    .then(|| {
                        view! { <Notice tone=Tone::Bad>{t.at("gate.invalid_config")}</Notice> }
                    })
            }}
            {features.trouble()}
            {move || {
                done.get()
                    .then(|| {
                        view! {
                            <Notice tone=Tone::Good close=move |()| done.set(false)>
                                {t.at("gate.saved_flash")}
                            </Notice>
                        }
                    })
            }}
            {switch}
            {content}
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::detail;
    use super::*;
    use crate::catalog::Offers;
    use crate::testing::event;

    fn saved() -> Gate {
        let saved = json!({ "progressionGate": {
            "gateProblemId": "p1", "unlockTargetIds": ["p2"], "defaultPolicy": "required",
            "completionBonus": 0,
            "teamOverrides": {
                "t1": { "policy": "off", "completionBonus": 50 }, "gone": { "completionBonus": -1 },
            },
        } });
        event(saved).progression_gate.expect("a gate")
    }

    fn teams() -> Vec<Team> {
        event(json!({ "teams": [
            { "teamId": "t1", "internalSlug": "red" }, { "teamId": "t2", "internalSlug": "blue" },
        ] }))
        .teams
    }

    #[test]
    fn keeps_what_was_saved_and_leaves_out_what_says_nothing() {
        let mut draft = Draft::of(Some(&saved()));
        let expected = json!({
            "gateProblemId": "p1", "unlockTargetIds": ["p2"], "defaultPolicy": "required",
            "teamOverrides": { "t1": { "policy": "off", "completionBonus": 50 } },
        });
        assert_eq!(draft.body(&teams()), Ok(expected));
        // Points of its own do not take a team off the policy of the event.
        let own = Exception {
            bonus: "7".into(),
            ..Exception::new()
        };
        draft.exceptions = BTreeMap::from([("t2".into(), own)]);
        draft.bonus = "100000".into();
        let body = draft.body(&teams()).expect("a gate");
        assert_eq!(
            body["teamOverrides"],
            json!({ "t2": { "completionBonus": 7 } })
        );
        assert_eq!(body["completionBonus"], 100_000);
    }

    #[test]
    fn says_what_is_missing() {
        let mut draft = Draft::of(None);
        let teams = teams();
        assert_eq!(draft.body(&teams), Err("gate.error_gate_required"));
        draft.targets = vec!["p1".into()];
        draft.choose("p1".into());
        assert_eq!(draft.body(&teams), Err("gate.error_no_targets"));
        draft.targets = vec!["p2".into()];
        assert!(draft.body(&teams).is_ok());
        for wrong in ["100001", "-1", "1.5"] {
            draft.bonus = wrong.into();
            assert_eq!(draft.body(&teams), Err("gate.error_bonus_range"));
        }
    }

    #[test]
    fn explains_a_refusal() {
        crate::testing::screen(|shown| {
            let refused = |status, body: Value| Failure::Refused {
                status,
                text: body.to_string(),
                body,
            };
            let off = refused(
                409,
                json!({ "error": "feature_disabled", "message": "Off." }),
            );
            assert!(why_not_saved(shown.t, &off).contains("進行ゲートが無効"));
            let unknown =
                json!({ "error": "invalid_progression_gate", "message": "unknown_override_team" });
            assert!(
                why_not_saved(shown.t, &refused(400, unknown)).contains("このイベントにないチーム")
            );
            let other = refused(500, json!({ "message": "Broken." }));
            assert!(why_not_saved(shown.t, &other).contains("Broken."));
        });
    }

    #[test]
    fn everybody_sees_what_is_saved() {
        detail(json!({}), |watched| {
            Offers::provide(watched.console);
            let page = view! { <Saved gate=saved() /> }.to_html();
            assert!(page.contains("<code>p2") && page.contains("チームごとの設定 2 件"));
            let page = view! { <Editor saved=Some(saved()) done=RwSignal::new(false) /> };
            let page = page.to_html();
            assert!(page.contains("設定を削除</") && page.contains("設定を保存"));
            let page = view! { <Editor saved=None done=RwSignal::new(false) /> }.to_html();
            assert!(page.contains("ゲート問題を選択してください"));
            assert!(!page.contains("設定を削除</"));
        });
    }
}
