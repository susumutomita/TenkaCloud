//! Invitations to organize.

use leptos::prelude::*;
use serde_json::json;
use tenkacloud_ui::browser::origin;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, Cell, Field, Kind, Line, Loading, Panel, Radios, Row, Status, Table, Tone,
};
use tenkacloud_ui::time::local;

use super::ROLES;
use crate::invitations::{Codes, HOURS, Invitation, Items};
use crate::source::{RENEW, Source};
use crate::state::use_console;

fn row(t: T, source: Source<Items<Invitation>>, item: &Invitation) -> impl IntoView + use<> {
    let tone = match &*item.status {
        "used" => Tone::Good,
        _ => Tone::Info,
    };
    let status = t.text(&format!("members.invitation_{}", item.status));
    let place = path(["invitations", &item.invitation_id]);
    let withdraw = item.is_open().then(|| {
        view! {
            <Button off=source.off() press=move |()| source.make(Call::delete(place.clone()))>
                {t.at("members.withdraw")}
            </Button>
        }
    });
    let (subject, label) = (item.subject(t), item.label.clone());
    let expires = local(&item.expires_at);
    view! {
        <Row>
            <Cell>{subject}</Cell>
            <Cell>{label}</Cell>
            <Cell>{expires}</Cell>
            <Cell>
                <Status tone=tone>{status}</Status>
            </Cell>
            <Cell>{withdraw}</Cell>
        </Row>
    }
}

#[component]
pub fn Invited() -> impl IntoView {
    let t = use_t();
    let source =
        Source::<Items<Invitation>>::new(use_console(), Some(RENEW), || Call::get("invitations"));
    let role = RwSignal::new("Viewer".to_owned());
    let label = RwSignal::new(String::new());
    let made = RwSignal::new(Vec::new());
    let roles = move || {
        let role = |role: &str| {
            let name = t.text(&format!("members.role_{role}"));
            let can = t.text(&format!("members.role_{role}_can"));
            // The least of them says no more than its name.
            let can = if can == name { String::new() } else { can };
            (role.to_owned(), name, can)
        };
        ROLES.map(role).to_vec()
    };
    let invite = move |()| {
        let mut body = json!({ "role": role.get_untracked(), "hours": HOURS });
        let name = label.with_untracked(|label| label.trim().to_owned());
        if !name.is_empty() {
            body["label"] = json!(name);
        }
        source.attempt(async move {
            let call = Call::post("invitations").json(body);
            let answer = source.console.send::<Items<Invitation>>(call).await?;
            made.try_set(answer.items);
            label.try_set(String::new());
            Ok(())
        });
    };
    let table = move || {
        let Some(all) = source.value.get() else {
            let waits = source.error().is_none();
            return waits.then(|| view! { <Loading /> }).into_any();
        };
        if all.items.is_empty() {
            return view! { <p class="faint">{t.at("members.invitations_empty")}</p> }.into_any();
        }
        let heads = [
            "members.col_for",
            "members.col_label",
            "members.col_expires",
            "members.col_status",
            "members.col_action",
        ];
        let rows = move || {
            all.items
                .iter()
                .map(|item| row(t, source, item))
                .collect_view()
        };
        view! { <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows /> }.into_any()
    };
    view! {
        <Panel title=t.at("members.invite_organizer")>
            {source.trouble()}
            <Field label=t.at("members.role_label") group=true>
                <Radios
                    name="role"
                    options=Signal::derive(roles)
                    chosen=role
                    choose=move |chosen| role.set(chosen)
                />
            </Field>
            <Field label=t.at("members.label_label") about=t.at("members.label_hint")>
                <Line text=label example=t.at("members.label_example") />
            </Field>
            <div class="row">
                <Button kind=Kind::Primary off=source.off() busy=source.busy press=invite>
                    {t.at("members.invite_organizer")}
                </Button>
            </div>
            <Codes invitations=made address=origin() />
        </Panel>
        <Panel title=t.at("members.tab_invitations")>{table}</Panel>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn only_an_open_invitation_can_be_withdrawn() {
        screen(|shown| {
            let source =
                Source::<Items<Invitation>>::new(shown.console, None, || Call::get("invitations"));
            let page = |status: &str| {
                let item = json!({
                    "invitationId": "i", "role": "Operator", "status": status,
                    "expiresAt": "2026-01-01T00:00:00Z",
                });
                let item: Invitation = serde_json::from_value(item).expect("an invitation");
                row(shown.t, source, &item).to_html()
            };
            assert!(page("open").contains("招待を取り消す") && page("open").contains("運営"));
            let expired = page("expired");
            assert!(expired.contains("期限切れ") && !expired.contains("招待を取り消す"));
        });
    }
}
