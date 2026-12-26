//! An identity provider on no network. It checks what a real one would.
#![allow(dead_code, reason = "each test binary uses its own part")]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures_util::future::LocalBoxFuture;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, Transport};
use url::Url;

pub const ISSUER: &str = "https://login.customer.example/tenant";
pub const CLIENT: &str = "tenkacloud client";
pub const SECRET: &str = "s/ecret:with+signs";

type Forgery = Box<dyn Fn(&mut Value)>;

struct Signin {
    subject: String,
    nonce: String,
    challenge: String,
    redirect: String,
}

pub struct IdentityProvider {
    platform: Rc<dyn Platform>,
    issuer: String,
    key: RefCell<(String, SigningKey)>,
    codes: RefCell<HashMap<String, Signin>>,
    issued: Cell<usize>,
    pub down: Cell<bool>,
    /// Changes the claims of the next ID token.
    pub forge: RefCell<Option<Forgery>>,
    pub asked: RefCell<Vec<String>>,
}

fn encoded(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

pub fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).expect("key")
}

pub fn published(kid: &str, key: &SigningKey) -> Value {
    let point = key.verifying_key().to_sec1_point(false);
    let part = |range| URL_SAFE_NO_PAD.encode(&point.as_bytes()[range]);
    json!({ "keys": [
        { "kty": "oct", "kid": "shared", "k": "c2VjcmV0" },
        { "kty": "EC", "crv": "P-256", "use": "sig", "kid": kid, "x": part(1..33), "y": part(33..65) },
    ] })
}

pub fn sign(kid: &str, key: &SigningKey, claims: &Value) -> String {
    let header = encoded(&json!({ "alg": "ES256", "kid": kid }));
    let signed = format!("{header}.{}", encoded(claims));
    let signature: Signature = key.sign(signed.as_bytes());
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
}

impl IdentityProvider {
    pub fn new(platform: Rc<dyn Platform>) -> Rc<Self> {
        Self::at(ISSUER, platform)
    }
    pub fn at(issuer: &str, platform: Rc<dyn Platform>) -> Rc<Self> {
        Rc::new(Self {
            platform,
            issuer: issuer.to_owned(),
            key: RefCell::new(("first".to_owned(), signing_key(7))),
            codes: RefCell::default(),
            issued: Cell::new(0),
            down: Cell::new(false),
            forge: RefCell::default(),
            asked: RefCell::default(),
        })
    }

    pub fn rotate(&self, kid: &str, seed: u8) {
        *self.key.borrow_mut() = (kid.to_owned(), signing_key(seed));
    }

    /// Whether requests to this address are for this provider.
    pub fn serves(&self, url: &Url) -> bool {
        url.as_str().starts_with(&self.issuer)
    }

    /// What the person does in the browser: the address they are sent back to.
    pub fn sign_in(&self, authorization: &str, subject: &str) -> Url {
        let url = Url::parse(authorization).expect("address");
        assert!(authorization.starts_with(&format!("{}/authorize?", self.issuer)));
        let given: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(given["response_type"], "code");
        assert_eq!(given["client_id"], CLIENT);
        assert_eq!(given["scope"], "openid", "no address or name is asked for");
        assert_eq!(given["code_challenge_method"], "S256");
        self.issued.set(self.issued.get() + 1);
        let code = format!("code/{}", self.issued.get());
        let signin = Signin {
            subject: subject.to_owned(),
            nonce: given["nonce"].clone(),
            challenge: given["code_challenge"].clone(),
            redirect: given["redirect_uri"].clone(),
        };
        self.codes.borrow_mut().insert(code.clone(), signin);
        let mut back = Url::parse(&given["redirect_uri"]).expect("redirect");
        back.query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &given["state"]);
        back
    }

    fn token(&self, request: &Request) -> Response {
        let refused = |reason: &str| Response::new(400, json!({ "error": reason }).to_string());
        let encoded = |part| {
            let encode = percent_encoding::NON_ALPHANUMERIC;
            percent_encoding::utf8_percent_encode(part, encode).to_string()
        };
        let pair = STANDARD.encode(format!("{}:{}", encoded(CLIENT), encoded(SECRET)));
        if request.header_value("authorization") != Some(&*format!("Basic {pair}")) {
            return refused("invalid_client");
        }
        let form = url::form_urlencoded::parse(&request.body);
        let form: HashMap<String, String> = form.into_owned().collect();
        // A code works once.
        let Some(signin) = self.codes.borrow_mut().remove(&form["code"]) else {
            return refused("invalid_grant");
        };
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]));
        if challenge != signin.challenge || form["redirect_uri"] != signin.redirect {
            return refused("invalid_grant");
        }
        let now = self.platform.now() / 1000;
        let mut claims = json!({
            "iss": self.issuer, "aud": CLIENT, "sub": signin.subject, "nonce": signin.nonce,
            "iat": now, "exp": now + 300, "email": "someone@customer.example", "name": "Someone",
        });
        if let Some(forge) = self.forge.take() {
            forge(&mut claims);
        }
        let (kid, key) = &*self.key.borrow();
        let token = sign(kid, key, &claims);
        let answer = json!({ "access_token": "unused", "token_type": "Bearer", "id_token": token });
        Response::new(200, answer.to_string())
    }
}

#[async_trait(?Send)]
impl Transport for IdentityProvider {
    async fn send(&self, request: Request) -> Result<Response> {
        if self.down.get() {
            fail!("connection refused");
        }
        let path = request.url.as_str().strip_prefix(&self.issuer);
        let path = path.unwrap_or(request.url.as_str()).to_owned();
        self.asked.borrow_mut().push(path.clone());
        let address = |path: &str| format!("{}{path}", self.issuer);
        Ok(match (request.method, &*path) {
            ("GET", "/.well-known/openid-configuration") => {
                let described = json!({
                    "issuer": self.issuer,
                    "authorization_endpoint": address("/authorize"),
                    "token_endpoint": address("/token"),
                    "jwks_uri": address("/keys"),
                });
                Response::new(200, described.to_string())
            }
            ("GET", "/keys") => {
                let (kid, key) = &*self.key.borrow();
                Response::new(200, published(kid, key).to_string())
            }
            ("POST", "/token") => self.token(&request),
            _ => Response::new(404, "{}"),
        })
    }
    fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}
