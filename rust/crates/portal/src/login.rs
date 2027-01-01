//! Signing in with the key of a team or with an organization.

use leptos::ev;
use leptos::html;
use leptos::leptos_dom::helpers::window_event_listener;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use tenkacloud_ui::brand::BrandMark;
use tenkacloud_ui::browser;
use tenkacloud_ui::http::{Api, Call, Failure};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::router::use_router;
use tenkacloud_ui::session::Token;
use tenkacloud_ui::shell::Languages;
use tenkacloud_ui::sign_in::{Door, OrganizationSignIn, is_invitation, take_invite};

use crate::state::{MemberTeam, use_portal};

/// The keys of this screen's texts that a failed sign-in leads to.
fn refused(t: T, failure: &Failure) -> String {
    if failure.signed_out() {
        return t.text("login.err_wrong");
    }
    match failure {
        Failure::Refused { .. } => failure.to_string(),
        _ => t.text("home.auth_error_backend"),
    }
}

#[component]
fn ErrorLine(#[prop(into)] text: Signal<Option<String>>) -> impl IntoView {
    move || {
        text.get().map(|text| {
            view! {
                <div class="error-line" role="alert">
                    <span class="x">"!"</span>
                    {text}
                </div>
            }
        })
    }
}

/// `8,420`.
fn grouped(points: i64) -> String {
    format!("{},{:03}", points / 1000, points % 1000)
}

/// A ranking that is only there for its looks: before signing in there is none to show.
#[component]
fn Board() -> impl IntoView {
    let ticks = RwSignal::new(0);
    Effect::new(move || browser::every(1600, move || ticks.update(|ticks| *ticks += 1)));
    let rows = [
        ("team-shogun", 8420),
        ("team-honnoji", 7990),
        ("team-sekigahara", 7710),
    ];
    let row = move |(index, (name, points)): (i64, (&'static str, i64))| {
        let points = move || points + ticks.get() * (3 - index) * 7;
        view! {
            <div class=if index == 0 { "row lead" } else { "row" }>
                <span class="rank">{index + 1}</span>
                <span class="name">{name}</span>
                <span class="pts">{move || grouped(points())}</span>
            </div>
        }
    };
    (0..).zip(rows).map(row).collect_view()
}

#[component]
fn Stage() -> impl IntoView {
    let t = use_t();
    let lede = if use_portal().config().keys {
        "login.stage_lede"
    } else {
        "login.stage_lede_member"
    };
    view! {
        <aside class="stage">
            <div class="brand">
                <BrandMark size=22 />
                <span>"Tenka" <span class="sub">"Cloud"</span></span>
            </div>
            <div class="center">
                <div class="eyebrow">{t.at("login.stage_eyebrow")}</div>
                <h1>
                    <span>{t.at("login.stage_h1_a")}</span>
                    <em>{t.at("login.stage_h1_em")}</em>
                </h1>
                <p class="lede">{t.at(lede)}</p>
                <div class="live-card" aria-hidden="true">
                    <div class="head">
                        <span>"SECURITY BATTLE ROYALE"</span>
                        <span class="live">
                            <span class="d"></span>
                            "LIVE"
                        </span>
                    </div>
                    <Board />
                </div>
            </div>
            <div class="stage-foot">
                <span>"TenkaCloud"</span>
            </div>
        </aside>
    }
}

/// A seat in the battle that anybody can join.
#[component]
fn Practice(minutes: u64) -> impl IntoView {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Seat {
        team_login_key: String,
    }
    let t = use_t();
    let portal = use_portal();
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None);
    let play = move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let api = Api::new(&portal.config().base, Token::Cookie);
            let entered = match api.send::<Seat>(Call::post("portal/practice")).await {
                Ok(seat) => portal.sign_in(&seat.team_login_key).await,
                Err(failure) => Err(failure),
            };
            if let Err(failure) = entered {
                error.set(Some(t.text(match failure.status() {
                    429 => "login.practice_wait",
                    503 => "login.practice_full",
                    _ => "login.practice_failed",
                })));
                busy.set(false);
            }
        });
    };
    view! {
        <section class="practice" aria-label=t.at("login.practice_h")>
            <h3>{t.at("login.practice_h")}</h3>
            <p>{move || t.fill("login.practice_p", [("minutes", minutes.to_string())])}</p>
            <button class="submit" type="button" disabled=busy on:click=play>
                {t.at("login.practice_play")}
            </button>
            <ErrorLine text=error />
        </section>
    }
}

#[component]
fn TeamChoice(teams: Vec<MemberTeam>) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None);
    let choice = move |team: MemberTeam| {
        let id = team.team_id.clone();
        let choose = move |_| {
            busy.set(true);
            error.set(None);
            let id = id.clone();
            spawn_local(async move {
                if let Err(failure) = portal.choose(&id).await {
                    error.set(Some(refused(t, &failure)));
                    busy.set(false);
                }
            });
        };
        view! {
            <button type="button" class="team-choice" disabled=busy on:click=choose>
                <b>{team.event_name}</b>
                <span>{team.team_name.unwrap_or(team.team_id)}</span>
            </button>
        }
    };
    view! {
        <div class="kicker">{t.at("login.kicker")}</div>
        <h2>{t.at("login.choose_team_h")}</h2>
        <p class="event">{t.at("login.choose_team_p")}</p>
        <ErrorLine text=error />
        <div class="teams">{teams.into_iter().map(choice).collect_view()}</div>
    }
}

#[component]
fn KeyForm(
    key: RwSignal<String>,
    linked: RwSignal<bool>,
    #[prop(into)] done: Callback<()>,
) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let show = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None);
    let field = NodeRef::<html::Input>::new();
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let typed = key.get_untracked().trim().to_owned();
        if typed.is_empty() {
            error.set(Some(t.text("login.err_empty")));
            if let Some(field) = field.get_untracked() {
                let _ = field.focus();
            }
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match portal.sign_in(&typed).await {
                Ok(()) => done.run(()),
                Err(failure) => {
                    error.set(Some(refused(t, &failure)));
                    busy.set(false);
                }
            }
        });
    };
    let hint = move || match error.get() {
        Some(_) => view! { <ErrorLine text=error /> }.into_any(),
        None => view! { <div class="desc">{t.at("login.field_desc")}</div> }.into_any(),
    };
    view! {
        <form on:submit=submit novalidate>
            <div class="note">
                <span class="ic">"i"</span>
                <p>
                    <b>{t.at("login.note_lead")}</b>
                    " "
                    {t.at("login.note_body")}
                </p>
            </div>
            <div class="field">
                <div class="label">
                    <label class="name" for="team-login-key">
                        {t.at("login.field_label")}
                    </label>
                    <button
                        type="button"
                        class="reveal"
                        on:click=move |_| show.update(|show| *show = !*show)
                    >
                        {move || t.text(if show.get() { "login.hide" } else { "login.reveal" })}
                    </button>
                </div>
                <div class=move || if error.get().is_some() { "input err" } else { "input" }>
                    <input
                        id="team-login-key"
                        node_ref=field
                        type=move || if show.get() { "text" } else { "password" }
                        prop:value=key
                        spellcheck="false"
                        autocomplete="off"
                        placeholder=t.at("login.field_placeholder")
                        disabled=busy
                        on:input=move |event| {
                            linked.set(false);
                            key.set(event_target_value(&event));
                            error.set(None);
                        }
                    />
                </div>
                {hint}
            </div>
            <button
                class="submit"
                type="submit"
                disabled=move || busy.get() || key.with(|key| key.trim().is_empty())
            >
                {move || {
                    if busy.get() {
                        view! { <span class="spinner"></span> }.into_any()
                    } else {
                        t.text("login.submit").into_any()
                    }
                }}
            </button>
            {move || (linked.get() && !busy.get()).then(||view!{<crate::send::Transfer key=key.get()/>})}
        </form>
    }
}

#[component]
fn Remark(
    #[prop(into)] title: Signal<String>,
    #[prop(into)] text: Signal<String>,
) -> impl IntoView {
    view! {
        <div class="note" role="status">
            <span class="ic">"!"</span>
            <p>
                <b>{title}</b>
                " "
                {text}
            </p>
        </div>
    }
}

#[component]
pub fn Login() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let config = StoredValue::new(portal.config());
    let key = RwSignal::new(String::new());
    let linked = RwSignal::new(false);
    // Stays set while the key is edited, so that the page does not jump.
    let scanned = RwSignal::new(false);
    let invitation = RwSignal::new(None::<String>);
    let take = move || {
        let Some(invite) = take_invite() else {
            return;
        };
        if config.with_value(|config| config.organizations) && is_invitation(&invite) {
            invitation.set(Some(invite));
            portal.invited.set(true);
        } else {
            linked.set(
                !config.with_value(|c| c.in_page) && !is_invitation(&invite) && !invite.is_empty(),
            );
            scanned.set(linked.get_untracked());
            key.set(invite);
        }
    };
    // A link opened in this tab changes only what is behind the `#`, which loads nothing.
    Effect::new(move || {
        take();
        let listener = window_event_listener(ev::hashchange, move |_| take());
        on_cleanup(move || {
            listener.remove();
            portal.invited.set(false);
        });
    });
    let choice = Memo::new(move |_| {
        let teams = portal
            .member
            .with(|member| member.as_ref().map(|member| member.teams.clone()));
        teams.filter(|_| invitation.with(Option::is_none))
    });
    let form = move || {
        let config = config.get_value();
        let ended = move || {
            let text = if config.keys {
                "login.session_ended_body"
            } else {
                "login.session_ended_member"
            };
            portal.ended.get().then(|| {
                view! { <Remark title=t.at("login.session_ended_lead") text=t.at(text) /> }
            })
        };
        let practice = config
            .practice_minutes
            .filter(|_| invitation.with(Option::is_none));
        view! {
            <div class="kicker">{t.at("login.kicker")}</div>
            <h2>{t.at("login.submit")}</h2>
            <p class="event">
                <span class="pin"></span>
                {t.at(config.title())}
            </p>
            {ended}
            {choice
                .get()
                .is_some()
                .then(|| {
                    view! { <Remark title=t.at("login.no_team_h") text=t.at("login.no_team_p") /> }
                })}
            {practice.map(|minutes| view! { <Practice minutes=minutes /> })}
            {config
                .organizations
                .then(|| {
                    view! {
                        <OrganizationSignIn
                            base=config.base.clone()
                            door=Door::Portal
                            invitation=invitation
                        />
                    }
                })}
            {(config.organizations && config.keys)
                .then(|| view! { <div class="or">{t.at("organization_sign_in.or")}</div> })}
            {config
                .keys
                .then(|| view! { <KeyForm key=key linked=linked done=move |()| router.replace("/") /> })}
        }
    };
    view! {
        <div class="tc-login">
            <div class="auth" class:scanned=move || scanned.get()>
                <Stage />
                <main class="panel">
                    <div class="topbar">
                        <Languages />
                    </div>
                    <div class="form-wrap">
                        {move || match choice.get().filter(|teams| !teams.is_empty()) {
                            Some(teams) => view! { <TeamChoice teams=teams /> }.into_any(),
                            None => form().into_any(),
                        }}
                    </div>
                    <div class="legal">{t.at("login.legal")}</div>
                </main>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::Member;
    use crate::testing::screen;

    #[test]
    fn asks_for_the_key_of_a_team() {
        screen(json!({}), |shown| {
            shown.portal.session.set(None);
            let html = view! { <Login /> }.to_html();
            assert!(html.contains(r#"type="password""#), "{html}");
            assert!(!html.contains("organization"), "{html}");
            shown.portal.ended.set(true);
            let html = view! { <Login /> }.to_html();
            assert!(html.contains(&shown.t.text("login.session_ended_lead")));
        });
    }

    #[test]
    fn only_an_invite_offers_transfer_and_it_never_renders_a_link_by_default() {
        screen(json!({}), |shown| {
            shown.portal.session.set(None);
            let key = RwSignal::new("synthetic".to_owned());
            let linked = RwSignal::new(false);
            let form = || view! { <KeyForm key=key linked=linked done=|()| () /> }.to_html();
            assert!(!form().contains("invite-transfer"));
            linked.set(true);
            let html = form();
            assert!(html.contains("invite-transfer"));
            assert!(!html.contains("#invite="));
        });
    }

    #[test]
    fn offers_the_teams_of_a_member() {
        screen(json!({}), |shown| {
            let team = |id: &str| MemberTeam {
                event_name: "Spring".into(),
                team_id: id.into(),
                team_name: None,
            };
            let mut member = Member {
                member_id: "m1".into(),
                expires_at: 1,
                teams: vec![team("a"), team("b")],
                team_id: None,
            };
            shown.portal.member.set(Some(member.clone()));
            let html = view! { <Login /> }.to_html();
            assert_eq!(html.matches("team-choice").count(), 2);
            member.teams.clear();
            shown.portal.member.set(Some(member));
            let html = view! { <Login /> }.to_html();
            assert!(html.contains(&shown.t.text("login.no_team_h")));
        });
    }
}
