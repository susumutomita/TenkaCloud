//! The way from a browser to the identity provider of its organization and back.
//!
//! What the browser has to bring back lies sealed in a cookie of its own for a few minutes, so
//! that nobody can make this service write anything before they are known.

use http::header::{self, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tenkacloud_core::auth::{Sealer, claimed_tenant, valid_tenant};
use tenkacloud_core::error::{Fault, Result, refuse, refuse_as};
use tenkacloud_core::front::{Head, MAX_BODY, Role, SESSION_COOKIE, guessed_credential};
use tenkacloud_core::identity::{Identity, no_identity};
use tenkacloud_core::members::is_member_session;
use tenkacloud_core::{bail, js};
use tenkacloud_oidc::{Attempt, Provider};
use url::Url;

use crate::service::{Reply, Service, json, redirect, unknown_organization};

/// Where a provider sends browsers back to. Each application registers its own.
pub const CALLBACK: &str = "/auth/callback";
const ATTEMPT_COOKIE: &str = "__Host-tenkacloud-sign-in";
const ATTEMPT: &[u8] = b"TenkaCloud sign-in attempt v1";
const ATTEMPT_MS: i64 = 10 * 60_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asked {
    organization: Option<String>,
    invitation: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Begun {
    attempt: Attempt,
    issuer: String,
    client_id: String,
    invitation: Option<String>,
    until: i64,
}

/// The paths below `/api` that begin and end a session.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Begin,
    End,
}

pub(crate) fn step(role: Role, head: &Head, path: &str) -> Option<Step> {
    let door = match role {
        Role::Admin => "/host/",
        Role::Participant => "/portal/",
    };
    let step = path.strip_prefix(door)?;
    match (head.method.as_str(), step) {
        ("POST", "sign-in") => Some(Step::Begin),
        ("POST", "sign-out") => Some(Step::End),
        _ => None,
    }
}

fn cookie(name: &str, value: &str, seconds: i64, same_site: &str) -> Result<HeaderValue> {
    let cookie = format!(
        "{name}={value}; Path=/; Max-Age={seconds}; Secure; HttpOnly; SameSite={same_site}"
    );
    HeaderValue::from_str(&cookie).map_err(|_| Fault::internal("Invalid cookie."))
}

fn started_elsewhere() -> Fault {
    refuse_as(
        400,
        "This sign-in was not begun in this browser, or too long ago. Sign in again.",
        "sign_in_expired",
    )
}

impl Service {
    fn callback(&self) -> String {
        let origin = self.site.origin.origin().ascii_serialization();
        format!("{origin}{CALLBACK}")
    }
    fn attempts(&self, organization: &str) -> Result<Sealer> {
        Sealer::new(&self.derive("organization", organization)?, ATTEMPT)
    }

    /// Answers where the browser has to go.
    pub(crate) async fn begin_sign_in(
        &self,
        head: &Head,
        body: impl AsyncFnOnce(usize) -> Result<String>,
    ) -> Result<Reply> {
        let asked = head.json(&body(MAX_BODY).await?)?;
        let Ok(Asked {
            organization,
            invitation,
        }) = Asked::deserialize(asked)
        else {
            bail!(400, "Name an organization, or bring an invitation.");
        };
        let invited = invitation.as_deref().and_then(claimed_tenant);
        let name = invited.or(organization).filter(|name| valid_tenant(name));
        let name = name.ok_or_else(no_identity)?;
        let door = self.site.role;
        let identity = async {
            let organization = self.organization(&name).await?;
            let invitation = invitation.as_deref();
            organization
                .run(async |host| host.sign_in_with(door, invitation))
                .await
        };
        let identity = identity.await.map_err(|error| match error.host_error() {
            Some(refusal) if refusal.kind == "unknown_organization" => no_identity(),
            _ => error,
        })?;
        let platform = &*self.machine.platform;
        let attempt = Attempt::begin(platform);
        let address = self
            .identities
            .begin(&provider(&identity), &self.callback(), &attempt)
            .await?;
        let begun = Begun {
            attempt,
            issuer: identity.issuer,
            client_id: identity.client_id,
            invitation,
            until: platform.now() + ATTEMPT_MS,
        };
        let begun = self
            .attempts(&name)?
            .seal(platform, &serde_json::to_vec(&begun)?)?;
        let mut reply = json(200, &json!({ "location": address.as_str() }));
        // The provider sends the browser here from another site, so this one has to be Lax.
        let kept = cookie(
            ATTEMPT_COOKIE,
            &format!("{name}.{begun}"),
            ATTEMPT_MS / 1000,
            "Lax",
        )?;
        reply.headers.append(header::SET_COOKIE, kept);
        Ok(reply)
    }

    /// The browser is back. Whatever happened, it goes on to the application, which says so.
    pub(crate) async fn complete_sign_in(&self, head: &Head, url: &Url) -> Result<Reply> {
        let (location, session) = match self.returned(head, url).await {
            Ok((session, lasts)) => {
                let session = cookie(SESSION_COOKIE, &session, lasts / 1000, "Strict")?;
                ("/login".to_owned(), Ok(session))
            }
            Err(error) => {
                let kind = match error.host_error() {
                    Some(refusal) => refusal.kind.clone(),
                    None => {
                        self.machine.platform.log(&error.to_string());
                        "internal_error".to_owned()
                    }
                };
                let kind = js::encode_uri_component(&kind);
                (format!("/login?sign-in={kind}"), Err(error))
            }
        };
        let mut reply = redirect(&location)?;
        match session {
            Ok(session) => {
                reply.headers.append(header::SET_COOKIE, session);
            }
            Err(error) => reply.guessed = guessed_credential(&error),
        }
        let over = cookie(ATTEMPT_COOKIE, "", 0, "Lax")?;
        reply.headers.append(header::SET_COOKIE, over);
        Ok(reply)
    }

    async fn returned(&self, head: &Head, url: &Url) -> Result<(String, i64)> {
        let kept = head
            .cookie(ATTEMPT_COOKIE)
            .and_then(|kept| kept.split_once('.'));
        let (name, begun) = kept.ok_or_else(started_elsewhere)?;
        if !valid_tenant(name) {
            return Err(started_elsewhere());
        }
        let begun = self.attempts(name)?.open(begun);
        let begun = begun.ok_or_else(started_elsewhere)?;
        let begun: Begun = serde_json::from_slice(&begun)?;
        let now = self.machine.platform.now();
        let said = |name: &str| {
            let mut found = url.query_pairs().filter(|(key, _)| key == name);
            match (found.next(), found.next()) {
                (Some((_, value)), None) => Some(value.into_owned()),
                _ => None,
            }
        };
        if begun.until <= now || said("state").as_deref() != Some(&*begun.attempt.state) {
            return Err(started_elsewhere());
        }
        // Another provider may not answer for this one.
        if said("iss").is_some_and(|issuer| issuer != begun.issuer) {
            return Err(started_elsewhere());
        }
        let Some(code) = said("code") else {
            return Err(refuse_as(
                403,
                "The identity provider let nobody in.",
                "sign_in_declined",
            ));
        };
        let door = self.site.role;
        let organization = self.organization(name).await?;
        let identity = organization
            .run(async |host| host.sign_in_with(door, None))
            .await?;
        if (&identity.issuer, &identity.client_id) != (&begun.issuer, &begun.client_id) {
            return Err(started_elsewhere());
        }
        let subject = self
            .identities
            .complete(
                &provider(&identity),
                &self.callback(),
                &begun.attempt,
                &code,
            )
            .await?;
        let invitation = begun.invitation.as_deref();
        let (session, until) = organization
            .run(async |host| host.enter(door, &identity, &subject, invitation))
            .await?;
        Ok((session, until - now))
    }

    /// Ends the session of this browser. A session that is over already ends as well.
    pub(crate) async fn sign_out(&self, head: &Head) -> Result<Reply> {
        let session = head.credential()?;
        if is_member_session(&session) {
            let name = claimed_tenant(&session);
            let name = name.ok_or_else(|| refuse(401, "Invalid credential."))?;
            let left = async {
                let organization = self.organization(&name).await?;
                organization.run(async |host| host.leave(&session)).await
            };
            match left.await {
                // Nothing is left to end, and whether there is such an organization is not for
                // strangers to know.
                Err(error) if unknown_organization(&error) => {}
                left => left?,
            }
        }
        let mut reply = json(200, &json!({ "revoked": true }));
        let over = cookie(SESSION_COOKIE, "", 0, "Strict")?;
        reply.headers.append(header::SET_COOKIE, over);
        Ok(reply)
    }
}

fn provider(identity: &Identity) -> Provider {
    Provider {
        issuer: identity.issuer.clone(),
        client_id: identity.client_id.clone(),
        client_secret: identity.client_secret.clone(),
    }
}
