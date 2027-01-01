//! Signing in with the key of the organizer or with an organization.

use leptos::ev;
use leptos::leptos_dom::helpers::window_event_listener;
use leptos::prelude::*;
use leptos::task::spawn_local;
use tenkacloud_ui::brand::BrandMark;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::shell::Languages;
use tenkacloud_ui::sign_in::{Arrow, Door, OrganizationSignIn, is_invitation, take_invite};

use crate::state::use_console;

/// An event that is only there for its looks: before signing in there is none to show.
#[component]
fn Sample() -> impl IntoView {
    let counters = [
        ("c ok", 8, "COMPLETE"),
        ("c info", 1, "IN PROGRESS"),
        ("c err", 1, "FAILED"),
    ];
    let counter = |(class, count, name)| {
        view! {
            <div class=class>
                <div class="n">{count}</div>
                <div class="l">
                    <span class="d"></span>
                    {name}
                </div>
            </div>
        }
    };
    view! {
        <div class="opcard" aria-hidden="true">
            <div class="head">
                <span>"OPEN ARENA · SEASON 01"</span>
                <span class="sb ok">
                    <span class="d"></span>
                    "RUNNING"
                </span>
            </div>
            <div class="row">
                <span class="name">"16 teams" <span class="sub">"8 problems"</span></span>
                <span class="sb info">
                    <span class="d"></span>
                    "DEPLOYING"
                </span>
            </div>
            <div class="counters">{counters.map(counter).collect_view()}</div>
        </div>
    }
}

#[component]
fn KeyForm(organizations: bool) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let key = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(
        console
            .expired_link
            .get_value()
            .then(|| t.text("local_host.expired_link")),
    );
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        // The key stays only as long as the request, also when it is refused.
        let typed = std::mem::take(&mut *key.write());
        if busy.get_untracked() || typed.is_empty() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if let Err(failure) = console.sign_in(&typed).await {
                let said = failure
                    .detail("message")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                error.set(Some(said.unwrap_or_else(|| failure.to_string())));
                busy.set(false);
            }
        });
    };
    let (reset, commands) = if organizations {
        let commands = view! {
            <ul>
                <li><code>"tenkacloud reset aws"</code> " (AWS)"</li>
                <li><code>"tenkacloud reset cloudflare"</code> " (Cloudflare)"</li>
                <li>
                    <code>"tenkacloud cloud reset"</code>
                    " ("
                    {t.at("members.login_reset_elsewhere")}
                    ")"
                </li>
            </ul>
            <p>{t.at("members.login_reset_after")}</p>
        };
        ("members.login_reset_body", Some(commands))
    } else {
        ("local_host.login_reset_body", None)
    };
    view! {
        <form on:submit=submit novalidate>
            {move || {
                error
                    .get()
                    .map(|error| {
                        view! {
                            <div class="error-line" role="alert">
                                <span class="x">"!"</span>
                                {error}
                            </div>
                        }
                    })
            }}
            <div class="field">
                <label class="label" for="organizer-key">
                    {t.at("local_host.login_key_label")}
                </label>
                <div class="input">
                    <input
                        id="organizer-key"
                        type="password"
                        prop:value=key
                        autocomplete="off"
                        aria-describedby="organizer-key-reset"
                        disabled=busy
                        on:input=move |event| key.set(event_target_value(&event))
                    />
                </div>
            </div>
            <button
                type="submit"
                class="sso"
                disabled=move || busy.get() || key.with(String::is_empty)
            >
                {move || {
                    t.text(
                        if busy.get() {
                            "local_host.login_signing_in"
                        } else {
                            "local_host.login_submit"
                        },
                    )
                }} <Arrow />
            </button>
            <div class="note">
                <span class="ic">"i"</span>
                <div id="organizer-key-reset">
                    <p>
                        <b>{t.at("local_host.login_reset_lead")}</b>
                        " "
                        {t.at(reset)}
                    </p>
                    {commands}
                </div>
            </div>
        </form>
    }
}

#[component]
pub fn Login() -> impl IntoView {
    let t = use_t();
    let config = use_console().config();
    let invitation = RwSignal::new(None);
    let organizations = config.organizations;
    if organizations {
        let take = move || {
            if let Some(invited) = take_invite().filter(|invite| is_invitation(invite)) {
                invitation.set(Some(invited));
            }
        };
        Effect::new(move || {
            take();
            let listener = window_event_listener(ev::hashchange, move |_| take());
            on_cleanup(move || listener.remove());
        });
    }
    let either = |organization: &'static str, key: &'static str| {
        t.at(if organizations { organization } else { key })
    };
    view! {
        <div class="tc-console-auth">
            <div class="auth">
                <aside class="stage">
                    <div class="brand">
                        <BrandMark size=22 />
                        <span>"Tenka" <span class="sub">"Cloud"</span></span>
                        <span class="plane">
                            {either("login.plane_label", "login.local_plane_label")}
                        </span>
                    </div>
                    <div class="center">
                        <div class="eyebrow">
                            {either("login.stage_eyebrow", "login.local_stage_eyebrow")}
                        </div>
                        <h1>
                            <span>{t.at("login.stage_h1_lead")}</span>
                            <em>{t.at("login.stage_h1_em")}</em>
                        </h1>
                        <p class="lede">{t.at("login.stage_lede")}</p>
                        <Sample />
                    </div>
                    <div class="stage-foot">
                        <span>{t.at("login.foot_event")}</span>
                    </div>
                </aside>
                <main class="panel">
                    <div class="topbar">
                        <Languages />
                    </div>
                    <div class="form-wrap">
                        <div class="kicker">{t.at("login.kicker")}</div>
                        <h2>{either("members.login_title", "local_host.login_title")}</h2>
                        <p class="subtitle">
                            {either(
                                if config.keys {
                                    "members.login_key_subtitle"
                                } else {
                                    "members.login_subtitle"
                                },
                                "local_host.login_subtitle",
                            )}
                        </p>
                        {organizations
                            .then(|| {
                                view! {
                                    <OrganizationSignIn
                                        base=config.base.clone()
                                        door=Door::Host
                                        invitation=invitation
                                    />
                                }
                            })}
                        {(organizations && config.keys)
                            .then(|| {
                                view! { <div class="or">{t.at("organization_sign_in.or")}</div> }
                            })}
                        {config.keys.then(|| view! { <KeyForm organizations=organizations /> })}
                    </div>
                </main>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen_of;

    #[test]
    fn asks_for_what_the_server_accepts() {
        screen_of(
            |config| config.organizations = false,
            |_| {
                let page = view! { <Login /> }.to_html();
                assert!(page.contains("organizer-key") && !page.contains("class=\"or\""));
            },
        );
        screen_of(
            |config| config.organizations = true,
            |_| {
                let page = view! { <Login /> }.to_html();
                assert!(page.contains("organizer-key") && page.contains("class=\"or\""));
                assert!(
                    page.contains("デプロイした人は「主催者キー」の欄"),
                    "{page}"
                );
                assert!(page.contains("<code>tenkacloud reset aws</code>"), "{page}");
            },
        );
        screen_of(
            |config| (config.organizations, config.keys) = (true, false),
            |_| {
                let page = view! { <Login /> }.to_html();
                assert!(!page.contains("organizer-key") && !page.contains("主催者キー"));
            },
        );
    }
}
