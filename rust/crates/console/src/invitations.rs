//! People of an organization, and how they are invited.

use leptos::prelude::*;
use serde::Deserialize;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Cell, Copy, Notice, Row, Table, Tone};
use tenkacloud_ui::time::local;

use crate::config::invite;

/// How long an invitation can be used.
pub const HOURS: u32 = 72;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Items<A> {
    pub items: Vec<A>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seat {
    pub event_id: String,
    pub team_id: String,
    pub team_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub member_id: String,
    pub label: Option<String>,
    /// Only organizers have one.
    pub role: Option<String>,
    pub enabled: bool,
    pub teams: Vec<Seat>,
    pub signed_in_at: String,
    /// What a cloud issued already goes on until then, also for somebody who was shown out.
    pub cloud_access_until: Option<String>,
}

impl Member {
    pub fn name(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.member_id)
    }

    /// Refuses whatever this person asks from now on.
    pub fn show_out(&self) -> Call {
        Call::delete(path(["members", &self.member_id]))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    pub invitation_id: String,
    pub event_id: Option<String>,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub label: Option<String>,
    pub role: Option<String>,
    pub status: String,
    pub expires_at: String,
    /// Only in the answer that creates it.
    pub code: Option<String>,
}

impl Invitation {
    pub fn is_open(&self) -> bool {
        self.status == "open"
    }

    /// The role or the team that it leads to.
    pub fn subject(&self, t: T) -> String {
        match &self.role {
            Some(role) => t.text(&format!("members.role_{role}")),
            None => {
                let team = self.team_name.as_ref().or(self.team_id.as_ref());
                team.cloned().unwrap_or_default()
            }
        }
    }
}

/// New invitations. Their codes are in this answer only, so they stay until the next ones.
#[component]
pub fn Codes(
    invitations: RwSignal<Vec<Invitation>>,
    /// Where these people sign in.
    #[prop(into)]
    address: String,
) -> impl IntoView {
    let t = use_t();
    let address = StoredValue::new(address);
    let link = move |item: &Invitation| {
        let code = item.code.as_deref().unwrap_or_default();
        address.with_value(|address| invite(address, code))
    };
    let row = move |item: Invitation| {
        let (subject, link) = (item.subject(t), Signal::stored(link(&item)));
        view! {
            <Row>
                <Cell>{subject}</Cell>
                <Cell>{item.label}</Cell>
                <Cell>{local(&item.expires_at)}</Cell>
                <Cell>
                    <Copy text=link label=t.at("members.copy_link") />
                </Cell>
            </Row>
        }
    };
    let rows = move || invitations.get().into_iter().map(row).collect_view();
    let all = move || {
        let line = |item: &Invitation| {
            let label = item.label.clone().unwrap_or_default();
            [item.subject(t), label, link(item)].join("\t")
        };
        invitations.with(|items| items.iter().map(line).collect::<Vec<_>>().join("\n"))
    };
    let shown = Memo::new(move |_| invitations.with(|items| !items.is_empty()));
    move || {
        let heads = [
            "members.col_for",
            "members.col_label",
            "members.col_expires",
            "members.col_link",
        ];
        shown.get().then(|| {
            view! {
                <Notice tone=Tone::Warning title=t.at("members.codes_header")>
                    {t.at("members.codes_body")}
                </Notice>
                <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows />
                <Copy text=Signal::derive(all) label=t.at("members.copy_links") />
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::screen;

    #[test]
    fn an_invitation_leads_to_a_role_or_a_team() {
        screen(|shown| {
            let invitation = |added| {
                let whole = json!({
                    "invitationId": "i", "status": "open", "expiresAt": "2026-01-01T00:00:00Z",
                    "code": "a+b",
                });
                let whole = crate::testing::with(whole, added);
                serde_json::from_value::<Invitation>(whole).expect("an invitation")
            };
            let role = invitation(json!({ "role": "Viewer", "label": "Osaka" }));
            let team = invitation(json!({ "teamId": "t1", "teamName": "Red" }));
            assert_eq!(role.subject(shown.t), "閲覧のみ");
            assert_eq!(team.subject(shown.t), "Red");
            assert_eq!(invitation(json!({ "teamId": "t1" })).subject(shown.t), "t1");
            let given = RwSignal::new(Vec::new());
            let codes = move || view! { <Codes invitations=given address="https://a.example" /> };
            assert!(!codes().to_html().contains("リンク"));
            given.set(vec![role, team]);
            let page = codes().to_html();
            assert!(page.contains("Osaka") && page.contains("今すぐコピー"));
        });
    }
}
