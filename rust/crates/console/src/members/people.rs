//! Everybody who has signed in.

use leptos::prelude::*;
use serde_json::json;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::http::{Call, path};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{
    Button, Cell, Choice, Confirm, Dialog, Field, Foot, Kind, Line, Loading, Notice, Panel, Row,
    Status, Table, Tone,
};
use tenkacloud_ui::time::{local, now};

use super::ROLES;
use crate::invitations::{Items, Member};
use crate::source::{RENEW, Source};
use crate::state::use_console;

/// What was asked about one of them. The person stays known while the dialog closes.
#[derive(Clone, Copy)]
struct Asked {
    member: RwSignal<Option<Member>>,
    renames: RwSignal<bool>,
    shows_out: RwSignal<bool>,
}

fn change(member: &str, what: serde_json::Value) -> Call {
    Call::patch(path(["members", member])).json(what)
}

/// One of them. Its parts change in place, so that an open choice stays open.
#[component]
fn Person(id: String, source: Source<Items<Member>>, asked: Asked) -> impl IntoView {
    let t = use_t();
    let you = source.console.session.with_untracked(|session| {
        session
            .as_ref()
            .and_then(|session| session.member_id.clone())
    });
    let is_you = you.as_ref() == Some(&id);
    let id = StoredValue::new(id);
    let member = Memo::new(move |_| {
        let find = |all: &Items<Member>| {
            let mut all = all.items.iter();
            let found = id.with_value(|id| all.find(|member| member.member_id == *id));
            found.cloned()
        };
        source.value.with(|all| all.as_ref().and_then(find))
    });
    let of = move |what: fn(&Member) -> String| {
        move || member.with(|member| member.as_ref().map(what).unwrap_or_default())
    };
    let ask = move |which: RwSignal<bool>| {
        asked.member.set(member.get_untracked());
        which.set(true);
    };
    let enabled = Memo::new(move |_| member.with(|it| it.as_ref().is_some_and(|it| it.enabled)));
    let role = Memo::new(move |_| member.with(|it| it.as_ref().and_then(|it| it.role.clone())));
    let options = move || {
        let option = |role: &str| (role.to_owned(), t.text(&format!("members.role_{role}")));
        ROLES.map(option).to_vec()
    };
    let choose = move |chosen: String| {
        if role.get_untracked().as_ref() != Some(&chosen) {
            source.make(id.with_value(|id| change(id, json!({ "role": chosen }))));
        }
    };
    let may_be = move || match (enabled.get(), role.get()) {
        (true, Some(_)) => view! {
            <Choice
                options=Signal::derive(options)
                chosen=Signal::derive(move || role.get().unwrap_or_default())
                choose=choose
                label=t.text("members.col_role")
                off=source.off()
            />
        }
        .into_any(),
        (_, role) => {
            let role = role.unwrap_or_else(|| "participant".into());
            t.text(&format!("members.role_{role}")).into_any()
        }
    };
    let status = move || {
        let (tone, key) = match enabled.get() {
            true => (Tone::Good, "members.enabled"),
            false => (Tone::Info, "members.shown_out"),
        };
        view! { <Status tone=tone>{t.at(key)}</Status> }
    };
    let actions = move || {
        view! {
            <div class="row">
                <Button off=source.off() press=move |()| ask(asked.renames)>
                    {t.at("members.label_edit")}
                </Button>
                {move || {
                    enabled
                        .get()
                        .then(|| {
                            view! {
                                <Button off=source.off() press=move |()| ask(asked.shows_out)>
                                    {t.at("members.show_out")}
                                </Button>
                            }
                        })
                }}
            </div>
        }
    };
    let teams = |member: &Member| {
        let name = |seat: &crate::invitations::Seat| {
            seat.team_name.as_ref().unwrap_or(&seat.team_id).clone()
        };
        member.teams.iter().map(name).collect::<Vec<_>>().join(", ")
    };
    view! {
        <Row>
            <Cell>
                <div>{of(|member| member.label.clone().unwrap_or_default())}</div>
                {is_you.then(|| view! { <div>{t.at("members.you")}</div> })}
                <code class="small">{id.get_value()}</code>
            </Cell>
            <Cell>{may_be}</Cell>
            <Cell>{of(teams)}</Cell>
            <Cell>{of(|member| local(&member.signed_in_at))}</Cell>
            <Cell>{status}</Cell>
            <Cell>{actions}</Cell>
        </Row>
    }
}

#[component]
fn Rename(member: Member, open: RwSignal<bool>, save: Callback<(String, String)>) -> impl IntoView {
    let t = use_t();
    let label = RwSignal::new(member.label.unwrap_or_default());
    let send = move |()| {
        open.set(false);
        save.run((member.member_id.clone(), label.get_untracked()));
    };
    view! {
        <Field label=t.at("members.label_label") about=t.at("members.label_hint")>
            <Line text=label example=t.at("members.label_example") />
        </Field>
        <Foot>
            <Button press=move |()| open.set(false)>{t.at("parts.cancel")}</Button>
            <Button kind=Kind::Primary press=send>
                {t.at("members.label_save")}
            </Button>
        </Foot>
    }
}

#[component]
pub fn People() -> impl IntoView {
    let t = use_t();
    let source = Source::<Items<Member>>::new(use_console(), Some(RENEW), || Call::get("members"));
    let ids = Memo::new(move |_| {
        let ids = |all: &Items<Member>| {
            let ids = all.items.iter().map(|member| member.member_id.clone());
            ids.collect::<Vec<_>>()
        };
        source.value.with(|all| all.as_ref().map(ids))
    });
    let asked = Asked {
        member: RwSignal::new(None),
        renames: RwSignal::new(false),
        shows_out: RwSignal::new(false),
    };
    // Until when somebody who was shown out can still use a cloud.
    let lasting = RwSignal::new(None::<String>);
    let show_out = move |()| {
        asked.shows_out.set(false);
        let Some(member) = asked.member.get_untracked() else {
            return;
        };
        source.attempt(async move {
            let gone = source.console.send::<Member>(member.show_out()).await?;
            let until = gone
                .cloud_access_until
                .filter(|until| parse_date(until).is_some_and(|until| until > now()));
            lasting.try_set(until.map(|until| local(&until)));
            Ok(())
        });
    };
    let save = Callback::new(move |(member, label): (String, String)| {
        source.make(change(&member, json!({ "label": label.trim() })));
    });
    let table = move || {
        let heads = [
            "members.col_member",
            "members.col_role",
            "members.col_team",
            "members.col_signed_in",
            "members.col_status",
            "members.col_action",
        ];
        let rows = move || {
            view! {
                <For
                    each=move || ids.get().unwrap_or_default()
                    key=String::clone
                    children=move |id| view! { <Person id=id source=source asked=asked /> }
                />
            }
        };
        view! { <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows /> }
    };
    let state = Memo::new(move |_| ids.with(|ids| ids.as_ref().map(Vec::is_empty)));
    let question = move || {
        let name = asked.member.with(|member| {
            member
                .as_ref()
                .map(|member| member.name().to_owned())
                .unwrap_or_default()
        });
        t.fill("members.show_out_confirm", [("name", name)])
    };
    view! {
        <Panel>
            {source.trouble()}
            {move || {
                let until = [("until", lasting.get()?)];
                Some(
                    view! {
                        <Notice tone=Tone::Warning title=t.at("members.cloud_access_header")>
                            {t.fill("members.cloud_access_body", until)}
                        </Notice>
                    },
                )
            }}
            {move || match state.get() {
                None if source.error().is_some() => ().into_any(),
                None => view! { <Loading /> }.into_any(),
                Some(true) => view! { <p class="faint">{t.at("members.empty")}</p> }.into_any(),
                Some(false) => table().into_any(),
            }}
        </Panel>
        <Dialog
            title=t.at("members.label_edit")
            open=asked.renames
            close=move |()| asked.renames.set(false)
        >
            {move || {
                let member = asked.member.get()?;
                Some(view! { <Rename member=member open=asked.renames save=save /> })
            }}
        </Dialog>
        <Confirm
            title=t.at("members.show_out")
            open=asked.shows_out
            action=t.at("members.show_out")
            off=source.off()
            act=show_out
        >
            <p>{question}</p>
        </Confirm>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn shows_who_somebody_is() {
        screen(|shown| {
            let member = |id: &str, enabled: bool, role: Option<&str>| {
                json!({
                    "memberId": id, "enabled": enabled, "role": role, "label": format!("Label {id}"),
                    "signedInAt": "2026-01-01T00:00:00Z",
                    "teams": [{ "eventId": "e", "teamId": "t", "teamName": "Red" }],
                })
            };
            let all = json!({ "items": [
                member("m1", true, Some("Admin")), member("m2", false, Some("Viewer")),
                member("m3", true, None),
            ] });
            shown.console.session.update(|session| {
                session.as_mut().expect("a session").member_id = Some("m1".into());
            });
            let source = Source::<Items<Member>>::new(shown.console, None, || Call::get("members"));
            source.value.set(serde_json::from_value(all).ok());
            let asked = Asked {
                member: RwSignal::new(None),
                renames: RwSignal::new(false),
                shows_out: RwSignal::new(false),
            };
            let row = |id: &str| {
                view! { <Person id=id.to_owned() source=source asked=asked /> }.to_html()
            };
            let you = row("m1");
            assert!(
                you.contains("あなた") && you.contains("aria-haspopup") && you.contains("Label m1")
            );
            // Nobody changes the role of somebody who was shown out, or of a participant.
            let gone = row("m2");
            assert!(
                gone.contains("閲覧のみ")
                    && gone.contains("利用停止")
                    && !gone.contains("aria-haspopup")
            );
            assert!(!gone.contains("利用を停止"));
            let participant = row("m3");
            assert!(participant.contains("参加者") && participant.contains("Red"));
        });
    }
}
