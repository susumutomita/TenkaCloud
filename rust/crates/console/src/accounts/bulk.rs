//! Many AWS accounts at once.

use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Area, Button, Cell, Field, Foot, Kind, Line, More, Notice, Pairs, Row, Status, Table, Tone,
};

use super::handout::{Handout, ROLE};
use super::setup::Guided;
use super::{PATH, is_account};
use crate::state::use_console;

/// What somebody pasted, as the server takes it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Pasted {
    accounts: Vec<Value>,
    defaults: Map<String, Value>,
    /// The one role of all these accounts.
    role: String,
}

/// The names in `object` that mean nothing here. The server would pass over a misspelled one.
fn strangers(object: &Map<String, Value>, known: &[&str]) -> Option<String> {
    let strange = object.keys().filter(|key| !known.contains(&key.as_str()));
    let strange: Vec<_> = strange.map(String::as_str).collect();
    (!strange.is_empty()).then(|| strange.join(", "))
}

fn entry(t: T, place: String, value: &Value) -> Result<Value, String> {
    let wrong = |key, name, what: &str| {
        let about = [("place", place.clone()), (name, what.to_owned())];
        Err(t.fill(key, about))
    };
    let (id, entry) = match value {
        Value::Object(entry) => {
            let known = ["awsAccountId", "region", "competitorRoleName", "alias"];
            if let Some(names) = strangers(entry, &known) {
                return wrong("competitor_accounts.bulk_wrong_names", "names", &names);
            }
            (
                entry.get("awsAccountId").unwrap_or(&Value::Null),
                value.clone(),
            )
        }
        id => (id, json!({ "awsAccountId": id })),
    };
    let said = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
    match id.as_str().is_some_and(is_account) {
        true => Ok(entry),
        false => wrong("competitor_accounts.bulk_wrong_id", "id", &said),
    }
}

/// Reads a list of accounts, or JSON. The server itself judges each account, one by one.
fn read(t: T, text: &str, role: &str) -> Result<Pasted, Vec<String>> {
    let text = text.trim();
    // One account alone is a number in JSON, but no number starts like this.
    let (accounts, defaults) = if text.starts_with(['{', '[']) {
        let whole: Value = serde_json::from_str(text)
            .map_err(|_| vec![t.text("competitor_accounts.bulk_wrong_json")])?;
        let defaults = whole.get("defaults").cloned().unwrap_or(json!({}));
        match whole {
            Value::Array(accounts) => (Some(accounts), defaults),
            whole => (
                whole.get("accounts").and_then(Value::as_array).cloned(),
                defaults,
            ),
        }
    } else {
        let ids = text.split(|part: char| part.is_whitespace() || part == ',');
        let ids = ids.filter(|id| !id.is_empty()).map(Value::from);
        (Some(ids.collect()), json!({}))
    };
    let (Some(accounts), Value::Object(defaults)) = (accounts, defaults) else {
        return Err(vec![t.text("competitor_accounts.bulk_wrong_shape")]);
    };
    if let Some(names) = strangers(&defaults, &["region", "competitorRoleName"]) {
        let about = [("place", "defaults".to_owned()), ("names", names)];
        return Err(vec![t.fill("competitor_accounts.bulk_wrong_names", about)]);
    }
    let (mut entries, mut wrong) = (Vec::new(), Vec::new());
    for (index, value) in accounts.iter().enumerate() {
        match entry(t, format!("{}", index + 1), value) {
            Ok(entry) => entries.push(entry),
            Err(why) => wrong.push(why),
        }
    }
    // Competitors get one set of values, so there can be one role only.
    let role = defaults
        .get("competitorRoleName")
        .and_then(Value::as_str)
        .unwrap_or(role);
    let mut roles: Vec<_> = entries
        .iter()
        .map(|entry| {
            entry
                .get("competitorRoleName")
                .and_then(Value::as_str)
                .unwrap_or(role)
                .to_owned()
        })
        .collect();
    roles.sort();
    roles.dedup();
    if roles.len() > 1 {
        let about = [("roles", roles.join(", "))];
        wrong.push(t.fill("competitor_accounts.bulk_wrong_roles", about));
    }
    match wrong.is_empty() {
        true => Ok(Pasted {
            accounts: entries,
            defaults,
            role: roles.pop().unwrap_or_default(),
        }),
        false => Err(wrong),
    }
}

impl Pasted {
    fn body(&self) -> Value {
        let mut defaults = self.defaults.clone();
        defaults.insert("competitorRoleName".into(), json!(self.role));
        json!({ "defaults": defaults, "accounts": self.accounts })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    aws_account_id: String,
    outcome: String,
    message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Report {
    results: Vec<Outcome>,
    created: u32,
    duplicate: u32,
    invalid: u32,
    failed: u32,
    /// Only if there are accounts that need something.
    #[serde(flatten)]
    handout: Option<Handout>,
}

impl Report {
    /// The accounts that are there now, and what their owners have to do.
    fn guided(&self) -> Option<Guided> {
        let is_there = |it: &&Outcome| ["created", "duplicate"].contains(&&*it.outcome);
        let there = self.results.iter().filter(is_there);
        // The list may name an account twice.
        let keys: BTreeSet<_> = there.map(|it| it.aws_account_id.clone()).collect();
        Some(Guided {
            keys: keys.into_iter().collect(),
            handout: self.handout.clone()?.needed()?,
        })
    }
}

#[component]
fn Results(report: Report) -> impl IntoView {
    let t = use_t();
    let row = move |result: Outcome| {
        let tone = match &*result.outcome {
            "created" => Tone::Good,
            "duplicate" => Tone::Warning,
            _ => Tone::Bad,
        };
        let outcome = format!("competitor_accounts.bulk_outcome_{}", result.outcome);
        view! {
            <Row>
                <Cell>
                    <code>{result.aws_account_id}</code>
                </Cell>
                <Cell>
                    <Status tone=tone>{t.text(&outcome)}</Status>
                </Cell>
                <Cell wrap=true>{result.message}</Cell>
            </Row>
        }
    };
    let counts = [
        ("created", report.created.to_string()),
        ("duplicate", report.duplicate.to_string()),
        ("invalid", (report.invalid + report.failed).to_string()),
    ];
    let tone = match report.created {
        0 => Tone::Warning,
        _ => Tone::Good,
    };
    let heads = vec![
        t.text("competitor_accounts.add_modal_account_id_label"),
        t.text("competitor_accounts.col_status"),
        t.text("competitor_accounts.bulk_col_detail"),
    ];
    let results = report.results;
    view! {
        <Notice tone=tone title=t.at("competitor_accounts.bulk_result_header")>
            {t.fill("competitor_accounts.bulk_result_summary", counts)}
        </Notice>
        <Table heads=heads rows=move || results.clone().into_iter().map(row).collect_view() />
    }
}

/// Registers what somebody pastes, and tells what became of each account.
#[component]
pub fn Import(
    busy: RwSignal<bool>,
    close: Callback<()>,
    added: Callback<()>,
    /// Goes on with what the owners of the accounts have to do.
    go_on: Callback<Guided>,
) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let (text, role) = (RwSignal::new(String::new()), RwSignal::new(ROLE.to_owned()));
    let failed = RwSignal::new(None::<String>);
    let done = RwSignal::new(None::<Report>);
    let pasted = Memo::new(move |_| {
        let nothing = text.with(|text| text.trim().is_empty());
        (!nothing).then(|| text.with(|text| role.with(|role| read(t, text, role))))
    });
    let wrong = move || Some(pasted.get()?.err()?.join(" / "));
    let note = move || {
        let count = pasted.get()?.ok()?.accounts.len();
        let count = [("count", count.to_string())];
        Some(t.fill("competitor_accounts.bulk_modal_parsed", count))
    };
    let off = move || !matches!(pasted.get(), Some(Ok(_))) || !console.is_owner();
    let send = move |()| {
        let Some(Ok(pasted)) = pasted.get_untracked() else {
            return;
        };
        busy.set(true);
        failed.set(None);
        spawn_local(async move {
            let call = Call::post(format!("{PATH}/bulk")).json(pasted.body());
            match console.send::<Report>(call).await {
                Ok(report) => {
                    done.try_set(Some(report));
                    added.run(());
                }
                Err(failure) => drop(failed.try_set(Some(failure.to_string()))),
            }
            busy.try_set(false);
        });
    };
    let region = move || {
        let region = console.config().region.unwrap_or_default();
        let region = view! { <code>{region}</code> }.into_any();
        view! { <Pairs items=vec![(t.text("competitor_accounts.add_modal_region_label"), region)] /> }
    };
    let form = move || {
        view! {
            {move || failed.get().map(|why| view! { <Notice tone=Tone::Bad>{why}</Notice> })}
            <Field
                label=t.at("competitor_accounts.bulk_modal_input_label")
                about=t.at("competitor_accounts.bulk_modal_input_description")
                note=Signal::derive(move || note().unwrap_or_default())
                wrong=Signal::derive(wrong)
            >
                <Area
                    text=text
                    rows=10
                    off=busy
                    wrong=Signal::derive(move || wrong().is_some())
                    example=Signal::stored("222222222222\n333333333333\n444444444444".to_owned())
                />
            </Field>
            <More title=t.at("competitor_accounts.add_modal_more")>
                <Field
                    label=t.at("competitor_accounts.add_modal_role_label")
                    about=t.at("competitor_accounts.bulk_modal_role_description")
                >
                    <Line text=role off=busy />
                </Field>
                {region()}
            </More>
            <Foot>
                <Button off=busy press=close>{t.at("competitor_accounts.bulk_modal_cancel")}</Button>
                <Button kind=Kind::Primary off=Signal::derive(off) busy=busy press=send>
                    {t.at("competitor_accounts.bulk_modal_submit")}
                </Button>
            </Foot>
        }
    };
    move || match done.get() {
        Some(report) => {
            let guided = report.guided();
            view! {
                <Results report=report />
                <Foot>
                    <Button press=close>{t.at("competitor_accounts.bulk_modal_close")}</Button>
                    {guided
                        .map(|guided| {
                            view! {
                                <Button
                                    kind=Kind::Primary
                                    press=move |()| go_on.run(guided.clone())
                                >
                                    {t.at("competitor_accounts.bulk_modal_next")}
                                </Button>
                            }
                        })}
                </Foot>
            }
            .into_any()
        }
        None => form().into_any(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn reads_a_list_and_json() {
        screen(|shown| {
            let read = |text: &str| read(shown.t, text, ROLE);
            let one = |id: &str| json!({ "awsAccountId": id });
            let list = read("222222222222,\n 333333333333").expect("a list");
            assert_eq!(list.accounts, [one("222222222222"), one("333333333333")]);
            assert_eq!(list.body()["defaults"]["competitorRoleName"], ROLE);
            assert_eq!(
                read("[\"222222222222\"]").expect("ids").accounts,
                [one("222222222222")]
            );
            let whole = json!({
                "defaults": { "region": "us-east-1", "competitorRoleName": "Stack" },
                "accounts": [{ "awsAccountId": "222222222222", "alias": "Red" }],
            });
            let whole = read(&whole.to_string()).expect("a whole");
            assert_eq!(whole.role, "Stack");
            assert_eq!(whole.body()["defaults"]["region"], "us-east-1");
            assert_eq!(whole.accounts[0]["alias"], "Red");
        });
    }

    #[test]
    fn refuses_what_would_be_registered_wrongly() {
        screen(|shown| {
            let wrong = |value: Value| read(shown.t, &value.to_string(), ROLE).expect_err("wrong");
            assert_eq!(
                read(shown.t, "{", ROLE),
                Err(vec!["JSON として読めません".into()])
            );
            assert!(wrong(json!({ "items": [] }))[0].contains("accounts"));
            assert!(
                wrong(json!({ "accounts": [], "defaults": { "role": "x" } }))[0].contains("role")
            );
            let id = "222222222222";
            let rows = json!([{ "awsAccountId": id, "roleName": "x" }, 5, "12"]);
            let rows = wrong(rows);
            assert!(rows.len() == 3 && rows[0].contains("roleName") && rows[2].contains("12"));
            // One handout cannot tell about two roles.
            let roles =
                json!([id, { "awsAccountId": "333333333333", "competitorRoleName": "Other" }]);
            assert!(wrong(roles)[0].contains("Other"));
        });
    }

    #[test]
    fn tells_what_became_of_each_account() {
        screen(|_| {
            let report = json!({
                "results": [
                    { "awsAccountId": "222222222222", "outcome": "created" },
                    { "awsAccountId": "222222222222", "outcome": "duplicate" },
                    { "awsAccountId": "333333333333", "outcome": "invalid", "message": "Why." },
                ],
                "created": 1, "duplicate": 1, "invalid": 1, "failed": 0,
                "tenkaCloudAccountId": "999999999999", "externalId": "secret",
                "competitorRoleName": ROLE,
            });
            let report: Report = serde_json::from_value(report).expect("a report");
            let guided = report.guided().expect("what comes next");
            assert_eq!(guided.keys, ["222222222222"]);
            let page = view! { <Results report=report /> }.to_html();
            assert!(page.contains("Why.") && page.contains("登録 1 件"));
            // Nobody has to do anything for accounts that were there before.
            let known = json!({
                "results": [{ "awsAccountId": "222222222222", "outcome": "duplicate" }],
                "created": 0, "duplicate": 1, "invalid": 0, "failed": 0,
            });
            let known: Report = serde_json::from_value(known).expect("a report");
            assert_eq!(known.guided(), None);
        });
    }
}
