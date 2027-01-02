//! Keys that teams sign in with, right after an event is created. Its Teams tab shows them again.

use leptos::prelude::*;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Cell, Copy, Notice, Row, Table};

use crate::model::Team;
use crate::state::use_console;

/// One line for each team, ready for a table elsewhere.
fn lines(teams: &[Team], key: impl Fn(&Team) -> Option<&String>) -> String {
    let line = |team: &Team| Some(format!("{}\t{}", team.internal_slug, key(team)?));
    teams.iter().filter_map(line).collect::<Vec<_>>().join("\n")
}

/// One link for a single team, or private rows for the organizer to distribute separately.
pub fn invitation_text(console: crate::state::Console, teams: &[Team]) -> Option<String> {
    let config = console.config();
    let line = |team: &Team| {
        let link = config.invite(team.team_login_key.as_deref()?);
        Some(if teams.len() == 1 {
            link
        } else {
            format!("{}\t{link}", team.internal_slug)
        })
    };
    let rows = teams.iter().map(line).collect::<Option<Vec<_>>>()?;
    (!rows.is_empty()).then(|| rows.join("\n"))
}

/// Leave distribution instructions and copy actions visible without exposing values.
#[component]
fn Key(value: String, slug: String, visible: RwSignal<Option<String>>) -> impl IntoView {
    let t = use_t();
    let selected = slug.clone();
    let shown = Memo::new(move |_| visible.with(|current| current.as_ref() == Some(&selected)));
    let toggle = move |()| visible.set((!shown.get_untracked()).then(|| slug.clone()));
    view! {
        <div class="row private-key">
            <code>{move ||if shown.get(){value.clone()}else{"••••••••".to_owned()}}</code>
            <Button press=toggle>{move || t.text(if shown.get(){"event_create.hide_key"}else{"event_create.show_key"})}</Button>
        </div>
    }
}

/// The keys of people, each also as an address to open.
#[component]
pub fn LoginKeys(
    teams: Vec<Team>,
    #[prop(default=RwSignal::new(None))] visible: RwSignal<Option<String>>,
) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let all = lines(&teams, |team| team.team_login_key.as_ref());
    let row = move |team: Team| {
        let key = team.team_login_key.unwrap_or_default();
        let slug = team.internal_slug;
        let display = slug.clone();
        let invite = console.config().invite(&key);
        let label = t.fill(
            "event_create.login_keys_copy_invite",
            [("slug", slug.clone())],
        );
        view! {
            <Row>
                <Cell>
                    <code>{display}</code>
                </Cell>
                <Cell>
                    <Key value=key slug=slug visible=visible />
                </Cell>
                <Cell>
                    <Copy text=Signal::stored(invite) label=Signal::stored(label) />
                </Cell>
            </Row>
        }
    };
    let heads = [
        "event_create.login_keys_team",
        "event_create.login_keys_key",
        "event_create.login_keys_invite",
    ];
    let rows = move || teams.clone().into_iter().map(row).collect_view();
    view! {
        <Notice title=t.at("event_create.login_keys_header")>
            {t.at("event_create.login_keys_body")}
        </Notice>
        <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows />
        <Copy text=Signal::stored(all) label=t.at("event_create.login_keys_copy_all") />
    }
}

/// The keys of the agents of an event with divisions.
#[component]
pub fn AgentKeys(
    teams: Vec<Team>,
    #[prop(default=RwSignal::new(None))] visible: RwSignal<Option<String>>,
) -> impl IntoView {
    let t = use_t();
    let teams: Vec<_> = teams
        .into_iter()
        .filter(|team| team.agent_key.is_some())
        .collect();
    let all = lines(&teams, |team| team.agent_key.as_ref());
    let row = move |team: Team| {
        let display = team.internal_slug.clone();
        let division = team
            .division
            .map(|division| t.text(&format!("divisions.name_{division}")));
        view! {
            <Row>
                <Cell>
                    <code>{display}</code>
                </Cell>
                <Cell>{division}</Cell>
                <Cell>
                    <Key value=team.agent_key.unwrap_or_default() slug=team.internal_slug visible=visible />
                </Cell>
            </Row>
        }
    };
    let heads = [
        "event_create.login_keys_team",
        "divisions.col_division",
        "divisions.agent_key",
    ];
    (!teams.is_empty()).then(|| {
        let rows = move || teams.clone().into_iter().map(row).collect_view();
        view! {
            <h3>{t.at("divisions.agent_keys_header")}</h3>
            <p class="faint">{t.at("divisions.agent_keys_description")}</p>
            <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows />
            <Copy text=Signal::stored(all) label=t.at("divisions.agent_keys_copy_all") />
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{event, screen};

    #[test]
    fn shows_every_key_once_and_as_an_address() {
        screen(|_| {
            let teams = json!({ "teams": [
                { "teamId": "a", "internalSlug": "red", "teamLoginKey": "k/1", "division": "ai", "agentKey": "g1" },
                { "teamId": "b", "internalSlug": "blue", "teamLoginKey": "k2", "division": "human" },
            ] });
            let teams = event(teams).teams;
            assert_eq!(
                lines(&teams, |team| team.team_login_key.as_ref()),
                "red\tk/1\nblue\tk2"
            );
            assert_eq!(lines(&teams, |team| team.agent_key.as_ref()), "red\tg1");
            let page = view! { <LoginKeys teams=teams.clone() /> }.to_html();
            assert!(!page.contains("k/1") && !page.contains("k2"));
            let visible = RwSignal::new(Some("red".to_owned()));
            let page = view! { <LoginKeys teams=teams.clone() visible=visible /> }.to_html();
            assert!(page.contains("k/1") && !page.contains("k2"));
            visible.set(Some("blue".to_owned()));
            let page = view! { <LoginKeys teams=teams.clone() visible=visible /> }.to_html();
            assert!(page.contains("k2") && !page.contains("k/1"));
            let page = view! { <AgentKeys teams=teams.clone() /> }.to_html();
            assert!(!page.contains("g1"));
            visible.set(Some("red".to_owned()));
            let page = view! { <AgentKeys teams=teams.clone() visible=visible /> }.to_html();
            assert!(page.contains("g1") && !page.contains("blue"));
            assert_eq!(
                view! { <AgentKeys teams=vec![] /> }
                    .to_html()
                    .matches("table")
                    .count(),
                0
            );
        });
    }
}
