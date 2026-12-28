//! The conversation with a provider. Everything it answers is checked before it counts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tenkacloud_core::error::{Fault, Result, refuse_as};
use tenkacloud_core::fail;
use tenkacloud_core::platform::{Platform, random_token};
use tenkacloud_https::message::{Request, Transport, within};
use url::{Host, Url};

use crate::token::{Expected, KeySet, Rejection, Verified};

const ANSWER_MS: u64 = 10_000;
const MAX_ANSWER: usize = 256 * 1024;
/// Providers announce new keys well before they use them.
const KNOWN_MS: i64 = 10 * 60_000;
/// An unknown key makes the provider be asked again, but not for every token that names one.
const ASK_AGAIN_MS: i64 = 30_000;
/// A browser sends the same assertion of Access with every request. How long one that was
/// checked need not be checked again, and how many are remembered.
const ADMITTED_MS: i64 = 5 * 60_000;
const ADMITTED: usize = 1024;

/// How an organization is known to its provider.
#[derive(Debug, Clone)]
pub struct Provider {
    pub issuer: String,
    pub client_id: String,
    /// None for a public client; PKCE protects both kinds.
    pub client_secret: Option<String>,
}

/// One attempt to sign in, as the browser keeps it sealed until the provider sends it back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attempt {
    pub state: String,
    nonce: String,
    verifier: String,
}

impl Attempt {
    pub fn begin(platform: &dyn Platform) -> Self {
        Self {
            state: random_token(platform),
            nonce: random_token(platform),
            verifier: random_token(platform),
        }
    }
}

/// What a client's id and secret spell with `%`. Some providers do not undo it, so whatever may stay
/// as it is does.
const RESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Clone)]
struct Endpoints {
    authorization: Url,
    token: Url,
    keys: Url,
    /// Whether the secret goes in the form; the default is the `Authorization` header.
    secret_in_form: bool,
}

struct Published {
    keys: Rc<KeySet>,
    asked: i64,
}

/// What a provider told lately. Losing it costs a request and nothing else.
pub struct Client {
    transport: Rc<dyn Transport>,
    platform: Rc<dyn Platform>,
    endpoints: RefCell<HashMap<String, (Endpoints, i64)>>,
    keys: RefCell<HashMap<Url, Published>>,
    /// By the digest of what was sent, until when.
    admitted: RefCell<HashMap<[u8; 32], i64>>,
}

/// HTTPS, or a provider on this machine for rehearsals.
fn trusted(url: &Url) -> bool {
    let loopback = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        _ => false,
    };
    let plain = url.username().is_empty() && url.password().is_none() && url.fragment().is_none();
    plain && (url.scheme() == "https" || (url.scheme() == "http" && loopback))
}

/// An issuer as OpenID Connect defines it, spelled exactly as the provider spells it.
pub fn valid_issuer(issuer: &str) -> bool {
    Url::parse(issuer).is_ok_and(|url| trusted(&url) && url.query().is_none())
}

fn unavailable() -> Fault {
    refuse_as(
        503,
        "The identity provider did not answer as expected. Try again, or ask your organization's administrator.",
        "identity_provider_unavailable",
    )
}

fn not_accepted() -> Fault {
    refuse_as(
        401,
        "The identity provider's answer was not accepted. Sign in again.",
        "sign_in_rejected",
    )
}

fn rejected(what: &str, reason: &Rejection) -> Fault {
    Fault::internal(format!("{what} was not accepted: {}.", reason.reason()))
}

impl Client {
    pub fn new(transport: Rc<dyn Transport>, platform: Rc<dyn Platform>) -> Self {
        Self {
            transport,
            platform,
            endpoints: RefCell::default(),
            keys: RefCell::default(),
            admitted: RefCell::default(),
        }
    }

    /// The JSON answer to a request that a provider has to understand. Others learn only that it
    /// failed; the operator's log says how.
    async fn ask(&self, request: Request) -> Result<Value> {
        let exchange = request.method == "POST";
        let place = format!("{}{}", request.url.authority(), request.url.path());
        let mut declined = false;
        let answer = within(&*self.transport, ANSWER_MS, async {
            let request = request.header("accept", "application/json");
            let answer = self.transport.send(request).await?;
            let status = answer.status;
            if status != 200 {
                declined = exchange && (400..500).contains(&status) && status != 429;
                fail!("status {status}");
            }
            answer.json(MAX_ANSWER).await
        });
        answer.await.map_err(|error| {
            let reason = format!("The identity provider at {place} failed: {error}");
            self.platform.log(&reason);
            // It works, but not for this code.
            if declined {
                not_accepted()
            } else {
                unavailable()
            }
        })
    }

    async fn endpoints(&self, issuer: &str) -> Result<Endpoints> {
        let now = self.platform.now();
        if let Some((known, asked)) = self.endpoints.borrow().get(issuer)
            && (0..KNOWN_MS).contains(&(now - asked))
        {
            return Ok(known.clone());
        }
        if !valid_issuer(issuer) {
            fail!("Invalid issuer.");
        }
        let document = format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        );
        let document = Url::parse(&document).map_err(|_| unavailable())?;
        let described = self.ask(Request::get(document)).await?;
        let endpoint = |name: &str| {
            let url = described[name]
                .as_str()
                .and_then(|url| Url::parse(url).ok());
            url.filter(trusted)
        };
        let named = described["issuer"] == issuer;
        let (true, Some(authorization), Some(token), Some(keys)) = (
            named,
            endpoint("authorization_endpoint"),
            endpoint("token_endpoint"),
            endpoint("jwks_uri"),
        ) else {
            let reason = "The identity provider describes another issuer, or no usable endpoints.";
            self.platform.log(reason);
            return Err(unavailable());
        };
        let methods = described["token_endpoint_auth_methods_supported"].as_array();
        let supports =
            |name: &str| methods.is_some_and(|methods| methods.iter().any(|method| method == name));
        let found = Endpoints {
            authorization,
            token,
            keys,
            secret_in_form: supports("client_secret_post") && !supports("client_secret_basic"),
        };
        let mut endpoints = self.endpoints.borrow_mut();
        endpoints.insert(issuer.to_owned(), (found.clone(), now));
        Ok(found)
    }

    async fn verify(
        &self,
        published: &Url,
        token: &str,
        expected: &Expected<'_>,
    ) -> Result<std::result::Result<Verified, Rejection>> {
        let now = self.platform.now();
        let known = {
            let keys = self.keys.borrow();
            let known = keys.get(published);
            known.map(|known| (Rc::clone(&known.keys), now - known.asked))
        };
        if let Some((keys, age)) = known
            && (0..KNOWN_MS).contains(&age)
        {
            let verified = keys.verify(token, expected, now);
            if verified != Err(Rejection::UnknownKey) || age < ASK_AGAIN_MS {
                return Ok(verified);
            }
        }
        let keys = KeySet::read(&self.ask(Request::get(published.clone())).await?);
        if keys.is_empty() {
            self.platform
                .log("The identity provider publishes no usable key.");
            return Err(unavailable());
        }
        let keys = Rc::new(keys);
        let asked = Published {
            keys: Rc::clone(&keys),
            asked: now,
        };
        self.keys.borrow_mut().insert(published.clone(), asked);
        Ok(keys.verify(token, expected, now))
    }

    /// Whether somebody could sign in there now, before it is written down.
    pub async fn reachable(&self, issuer: &str) -> Result<()> {
        let published = self.endpoints(issuer).await?.keys;
        if KeySet::read(&self.ask(Request::get(published)).await?).is_empty() {
            self.platform
                .log("The identity provider publishes no usable key.");
            return Err(unavailable());
        }
        Ok(())
    }

    /// Where the browser goes to sign in. The provider sends it back to `redirect`.
    pub async fn begin(
        &self,
        provider: &Provider,
        redirect: &str,
        attempt: &Attempt,
    ) -> Result<Url> {
        let mut url = self.endpoints(&provider.issuer).await?.authorization;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&attempt.verifier));
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("scope", "openid")
            .append_pair("client_id", &provider.client_id)
            .append_pair("redirect_uri", redirect)
            .append_pair("state", &attempt.state)
            .append_pair("nonce", &attempt.nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(url)
    }

    /// Who signed in, for the `code` that the provider sent the browser back with.
    pub async fn complete(
        &self,
        provider: &Provider,
        redirect: &str,
        attempt: &Attempt,
        code: &str,
    ) -> Result<String> {
        let endpoints = self.endpoints(&provider.issuer).await?;
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect)
            .append_pair("client_id", &provider.client_id)
            .append_pair("code_verifier", &attempt.verifier);
        let secret = provider.client_secret.as_deref();
        if let Some(secret) = secret.filter(|_| endpoints.secret_in_form) {
            form.append_pair("client_secret", secret);
        }
        let mut request = Request::post(endpoints.token, form.finish())
            .header("content-type", "application/x-www-form-urlencoded");
        if let Some(secret) = secret.filter(|_| !endpoints.secret_in_form) {
            let encode = |part| utf8_percent_encode(part, RESERVED);
            let pair = format!("{}:{}", encode(&provider.client_id), encode(secret));
            request = request.header("authorization", format!("Basic {}", STANDARD.encode(pair)));
        }
        let mut answer = self.ask(request).await?;
        let Value::String(token) = answer["id_token"].take() else {
            self.platform
                .log("The identity provider issued no ID token.");
            return Err(unavailable());
        };
        let expected = Expected {
            issuer: &provider.issuer,
            audience: &provider.client_id,
            nonce: Some(&attempt.nonce),
        };
        let verified = self.verify(&endpoints.keys, &token, &expected).await?;
        let verified = verified.and_then(|token| match token.subject.is_empty() {
            true => Err(Rejection::Subject),
            false => Ok(token.subject),
        });
        verified.map_err(|reason| {
            let reason = rejected("An ID token", &reason).to_string();
            self.platform.log(&reason);
            not_accepted()
        })
    }

    /// Whether Cloudflare Access let this request through to the application with this tag. The
    /// header alone proves nothing: whoever reaches the service another way can send one.
    pub async fn admitted(&self, team: &str, audience: &str, assertion: &str) -> Result<()> {
        let now = self.platform.now();
        let digest: [u8; 32] = Sha256::digest(format!("{team} {audience} {assertion}")).into();
        if self
            .admitted
            .borrow()
            .get(&digest)
            .is_some_and(|until| *until > now)
        {
            return Ok(());
        }
        let issuer = format!("https://{team}.cloudflareaccess.com");
        let published = Url::parse(&format!("{issuer}/cdn-cgi/access/certs"));
        let published = published.map_err(|_| Fault::internal("Invalid Access team."))?;
        let expected = Expected {
            issuer: &issuer,
            audience,
            nonce: None,
        };
        let verified = self.verify(&published, assertion, &expected).await?;
        let verified = verified.map_err(|reason| {
            let reason = rejected("An assertion of Access", &reason).to_string();
            self.platform.log(&reason);
            refuse_as(403, "Sign in through Cloudflare Access.", "access_required")
        })?;
        let mut admitted = self.admitted.borrow_mut();
        admitted.retain(|_, until| *until > now);
        if admitted.len() < ADMITTED {
            admitted.insert(digest, verified.until.min(now + ADMITTED_MS));
        }
        Ok(())
    }
}
