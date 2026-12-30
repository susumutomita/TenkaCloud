//! Who organizes, and what this person may do.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tenkacloud_ui::browser::{self, Kept};
use tenkacloud_ui::http::{Api, Call, Failure};
use tenkacloud_ui::session::Token;
use tenkacloud_ui::sign_in::{Door, sign_out};
use tenkacloud_ui::time::now;

use crate::config::Config;

const SESSION: &str = "TenkaCloud.localHost.organizerSession";
/// How long the server accepts the cookie of an organization.
const COOKIE_LASTS: i64 = 8 * 60 * 60 * 1000;

/// What the server hands out for the key of the organizer. It stays in this tab.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issued {
    id_token: String,
    access_token: String,
    refresh_token: String,
    expires_at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub token: Token,
    refresh_token: Option<String>,
    pub expires_at: i64,
    /// An address or the name of an organization.
    pub name: Option<String>,
    pub member_id: Option<String>,
    /// Others only look.
    pub may_change: bool,
    /// Accounts and members are for owners only.
    pub is_owner: bool,
    /// Teams get keys. Otherwise each participant is invited.
    pub team_keys: bool,
}

/// Reads what a token says about its owner. The server checks it on every request.
fn claims(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let (_, claims, _) = (parts.next()?, parts.next()?, parts.next()?);
    let claims = URL_SAFE_NO_PAD.decode(claims.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&claims).ok()
}

impl Session {
    fn of(issued: Issued) -> Self {
        let claims = claims(&issued.id_token).unwrap_or_default();
        let text = |name: &str| claims.get(name).and_then(Value::as_str).map(str::to_owned);
        let may_change = text("custom:userRole").as_deref() == Some("TenantAdmin");
        Self {
            name: text("email"),
            member_id: text("sub"),
            may_change,
            is_owner: may_change && text("custom:organizerRole").as_deref() == Some("Admin"),
            team_keys: claims.get("custom:teamKeys") != Some(&Value::Bool(false)),
            token: Token::Key(issued.id_token),
            refresh_token: Some(issued.refresh_token),
            expires_at: issued.expires_at,
        }
    }
}

/// How the server answers when it is asked who is there.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    role: Option<String>,
    auth_method: Option<String>,
    member_id: Option<String>,
    organization: Option<String>,
    team_keys: Option<bool>,
}

impl Identity {
    fn session(self, now: i64) -> Option<Session> {
        let role = self.role?;
        if self.auth_method.as_deref() != Some("oidc") {
            return None;
        }
        Some(Session {
            token: Token::Cookie,
            refresh_token: None,
            expires_at: now + COOKIE_LASTS,
            name: self.organization,
            member_id: self.member_id,
            may_change: role != "Viewer",
            is_owner: role == "Admin",
            team_keys: self.team_keys != Some(false),
        })
    }
}

/// Everything the screens share. It lives as long as the page.
#[derive(Clone, Copy)]
pub struct Console {
    config: StoredValue<Config>,
    pub session: RwSignal<Option<Session>>,
    /// It is known whether somebody is signed in.
    pub expired_link: StoredValue<bool>,
    pub ready: RwSignal<bool>,
    /// The screen that somebody wanted before signing in.
    pub wanted: StoredValue<Option<String>>,
}

impl Console {
    pub fn provide(config: Config) -> Self {
        let console = Self {
            config: StoredValue::new(config),
            session: RwSignal::new(None),
            expired_link: StoredValue::new(false),
            ready: RwSignal::new(false),
            wanted: StoredValue::new(None),
        };
        provide_context(console);
        console
    }

    pub fn config(self) -> Config {
        self.config.get_value()
    }

    fn api(self, token: Token) -> Api {
        Api::new(&self.config.with_value(|config| config.base.clone()), token)
    }

    /// Asks as whoever is signed in. The session ends when the server does not know it any more.
    pub async fn send<T: DeserializeOwned>(self, call: Call) -> Result<T, Failure> {
        let session = self.session.try_get_untracked().flatten();
        let token = session.map_or(Token::Cookie, |session| session.token);
        let answer = self.api(token).send(call).await;
        if answer.as_ref().is_err_and(Failure::signed_out) {
            self.forget();
        }
        answer
    }

    /// The same for what answers with nothing of interest.
    pub async fn tell(self, call: Call) -> Result<(), Failure> {
        self.send::<Value>(call).await.map(drop)
    }

    /// What is asked of the session now signed in.
    fn who(self, asked: impl Fn(&Session) -> bool) -> bool {
        self.session
            .with(|session| session.as_ref().is_some_and(asked))
    }

    pub fn may_change(self) -> bool {
        self.who(|session| session.may_change)
    }

    pub fn is_owner(self) -> bool {
        self.who(|session| session.is_owner)
    }

    pub fn team_keys(self) -> bool {
        self.who(|session| session.team_keys)
    }

    /// For the buttons that change something.
    pub fn read_only(self) -> Signal<bool> {
        Signal::derive(move || !self.may_change())
    }

    fn kept(self) -> Option<Issued> {
        let issued: Issued = serde_json::from_str(&Kept::Tab.get(SESSION)?).ok()?;
        (issued.expires_at > now()).then_some(issued)
    }

    /// Finds out whether this tab or this browser is signed in already.
    pub async fn resume(self) {
        if let Some(code) = tenkacloud_ui::sign_in::take_fragment("open")
            && self.config.with_value(|config| config.keys)
            && self.login(json!({"code":code})).await.is_err()
        {
            self.expired_link.set_value(true);
        }
        if self.session.get_untracked().is_none()
            && let Some(issued) = self.kept()
        {
            let api = self.api(Token::Key(issued.id_token.clone()));
            match api.send::<Value>(Call::get("host/me")).await {
                Ok(_) => self.session.set(Some(Session::of(issued))),
                Err(Failure::Refused { .. }) => Kept::Tab.remove(SESSION),
                // The next time it may answer.
                Err(_) => (),
            }
        } else if self.session.get_untracked().is_none() {
            Kept::Tab.remove(SESSION);
        }
        if self.session.get_untracked().is_none()
            && self.config.with_value(|config| config.organizations)
        {
            let api = self.api(Token::Cookie);
            let who = api.send::<Identity>(Call::get("host/me")).await;
            self.session
                .set(who.ok().and_then(|who| who.session(now())));
        }
        self.ready.set(true);
    }

    pub async fn sign_in(self, key: &str) -> Result<(), Failure> {
        self.login(json!({ "key": key })).await
    }

    async fn login(self, credential: serde_json::Value) -> Result<(), Failure> {
        let call = Call::post("host/login").json(credential);
        let issued: Issued = self.api(Token::Cookie).send(call).await?;
        if let Ok(text) = serde_json::to_string(&issued) {
            Kept::Tab.set(SESSION, &text);
        }
        self.session.set(Some(Session::of(issued)));
        Ok(())
    }

    fn forget(self) {
        Kept::Tab.remove(SESSION);
        self.session.set(None);
    }

    pub fn sign_out(self) {
        let session = self.session.get_untracked();
        let base = self.config.with_value(|config| config.base.clone());
        self.forget();
        spawn_local(async move {
            let Some(refresh) = session.and_then(|session| session.refresh_token) else {
                let left = sign_out(&base, Door::Host).await;
                browser::open_here(match left {
                    Ok(()) => "/login",
                    Err(_) => "/login?sign-in=sign_out_failed",
                });
                return;
            };
            // Without an answer the session ends by itself. This tab has forgotten it.
            let call = Call::post("host/logout").json(json!({ "refreshToken": refresh }));
            let _ = Api::new(&base, Token::Cookie).send::<Value>(call).await;
            browser::open_here("/login");
        });
    }
}

pub fn use_console() -> Console {
    expect_context()
}

#[cfg(test)]
impl Session {
    /// An owner with a key.
    pub fn for_tests() -> Self {
        Self {
            token: Token::Key("t".into()),
            refresh_token: Some("r".into()),
            expires_at: i64::MAX,
            name: Some("owner@example.com".into()),
            member_id: Some("m1".into()),
            may_change: true,
            is_owner: true,
            team_keys: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(claims: &Value) -> String {
        format!("e30.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    fn session(claims: &Value) -> Session {
        Session::of(Issued {
            id_token: token(claims),
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_at: 1,
        })
    }

    #[test]
    fn reads_what_a_token_says() {
        let owner = session(&json!({
            "email": "運営@example.com", "sub": "m1",
            "custom:userRole": "TenantAdmin", "custom:organizerRole": "Admin",
        }));
        assert_eq!(owner.name.as_deref(), Some("運営@example.com"));
        assert!(owner.may_change && owner.is_owner && owner.team_keys);
        let viewer = session(
            &json!({ "custom:userRole": "TenantViewer", "custom:organizerRole": "Admin", "custom:teamKeys": false }),
        );
        assert!(!viewer.may_change && !viewer.is_owner && !viewer.team_keys);
        assert_eq!(claims("not a token"), None);
        assert_eq!(claims("a.%.c"), None);
    }

    #[test]
    fn knows_the_members_of_an_organization() {
        let session = |who: Value| {
            let who: Identity = serde_json::from_value(who).expect("identity");
            who.session(0)
        };
        let operator = json!({ "authMethod": "oidc", "role": "Operator", "organization": "acme", "teamKeys": false });
        let operator = session(operator).expect("session");
        assert!(operator.may_change && !operator.is_owner && !operator.team_keys);
        assert_eq!(operator.name.as_deref(), Some("acme"));
        let viewer = session(json!({ "authMethod": "oidc", "role": "Viewer" }));
        assert!(!viewer.expect("session").may_change);
        assert!(session(json!({ "authMethod": "key", "role": "Admin" })).is_none());
    }
}
