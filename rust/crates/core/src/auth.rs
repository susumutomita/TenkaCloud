//! Issued credentials: the organizer session, the participant portal's short-lived bearer, and
//! the per-key queue that protects read/verify/write across asynchronous verifiers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use crate::error::{Fault, Result};
use crate::platform::{Platform, random_token};
use crate::store::HostStore;

const ORGANIZER_SESSION_MS: i64 = 8 * 60 * 60 * 1000;

/// An organization's name on a shared service. Without the separator of the credentials that
/// begin with it, and short enough for [`PortalSessionSealer`]'s keys.
pub fn valid_tenant(value: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=20).contains(&value.len()) && value.bytes().all(plain)
}

/// A fresh secret. On a shared service it begins with its organization, which alone can check it.
pub fn issue_credential(platform: &dyn Platform, tenant: Option<&str>) -> String {
    let secret = random_token(platform);
    match tenant {
        Some(tenant) => format!("{tenant}-{secret}"),
        None => secret,
    }
}

/// The organization that a credential claims to belong to. Only that organization's records say
/// whether it is genuine.
pub fn claimed_tenant(credential: &str) -> Option<String> {
    let mut segments = credential.split('.');
    let tenant = match (segments.next()?, segments.next(), segments.next()) {
        (credential, None, None) | (_, Some(credential), None) => {
            credential.split_once('-')?.0.to_owned()
        }
        (_, Some(claims), Some(_)) => {
            let claims = URL_SAFE_NO_PAD.decode(claims).ok()?;
            let claims: Value = serde_json::from_slice(&claims).ok()?;
            claims.get("custom:tenantId")?.as_str()?.to_owned()
        }
        _ => return None,
    };
    valid_tenant(&tenant).then_some(tenant)
}

/// Membership in the store is the authority; the browser's copy of the claims is display only.
pub fn issue_organizer_session(
    store: &HostStore,
    platform: &dyn Platform,
    master_key: &str,
    now: i64,
    key_version: i64,
    tenant: Option<&str>,
) -> Result<Map<String, Value>> {
    let expires_at = now + ORGANIZER_SESSION_MS;
    let encode = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let payload = format!(
        "{}.{}",
        encode(json!({ "alg": "HS256", "typ": "JWT" })),
        encode(json!({
            "sub": "local-host",
            "jti": random_token(platform),
            "iss": "tenkacloud-local-host",
            "aud": "host-console",
            "custom:userRole": "TenantAdmin",
            "custom:organizerRole": "Admin",
            "custom:tenantId": tenant.unwrap_or("local-host"),
            "custom:tenantName": tenant.unwrap_or("Local competition"),
            "iat": now.div_euclid(1000),
            "exp": expires_at.div_euclid(1000),
        }))
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(master_key.as_bytes())
        .map_err(|error| Fault::internal(error.to_string()))?;
    mac.update(payload.as_bytes());
    let token = format!(
        "{payload}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    );
    let refresh = issue_credential(platform, tenant);
    store.add_session(&token, &refresh, expires_at, now, key_version)?;
    Ok(crate::object!({
        "idToken": token,
        "accessToken": token,
        "refreshToken": refresh,
        "expiresAt": expires_at,
    }))
}

/// Absolute lifetime. A session is never extended; the participant signs in again.
pub const PORTAL_SESSION_TTL_MS: i64 = 12 * 60 * 60 * 1000;
const PREFIX: &str = "tcps1.";
/// Bound into both the derived key and every token, so another use of the secret cannot pass.
const PURPOSE: &[u8] = b"TenkaCloud participant portal session v1";
const NONCE_BYTES: usize = 12;
const EXPIRY_BYTES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalSession {
    Active {
        login_key: String,
    },
    /// Authentic, but past its lifetime.
    Expired,
    Invalid,
}

/// Secrets that somebody else keeps for this service, or that lie in its rows. Each purpose has a
/// key of its own, and is bound into everything sealed for it.
pub struct Sealer {
    cipher: Aes256Gcm,
    /// What nonces are made of where nothing random is wanted.
    nonces: [u8; 32],
    purpose: &'static [u8],
}

impl Sealer {
    /// `secret` must carry at least 256 bits of entropy.
    pub fn new(secret: &str, purpose: &'static [u8]) -> Result<Self> {
        let mut keys = [0_u8; 64];
        Hkdf::<Sha256>::new(Some(b""), secret.as_bytes())
            .expand(purpose, &mut keys)
            .map_err(|error| Fault::internal(error.to_string()))?;
        // The first half is what it would be alone.
        let (key, rest) = keys.split_at(32);
        let cipher =
            Aes256Gcm::new_from_slice(key).map_err(|error| Fault::internal(error.to_string()))?;
        let nonces = rest
            .try_into()
            .map_err(|_| Fault::internal("Invalid derived nonce key length."))?;
        Ok(Self {
            cipher,
            nonces,
            purpose,
        })
    }

    pub fn seal(&self, platform: &dyn Platform, message: &[u8]) -> Result<String> {
        let mut nonce = [0_u8; NONCE_BYTES];
        platform.random(&mut nonce);
        self.frame(nonce, message)
    }
    /// The same for the same message, so that a row that nobody changed stays the same row.
    pub fn seal_alike(&self, message: &[u8]) -> Result<String> {
        let mut nonce = [0_u8; NONCE_BYTES];
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.nonces)
            .map_err(|error| Fault::internal(error.to_string()))?;
        mac.update(message);
        nonce.copy_from_slice(&mac.finalize().into_bytes()[..NONCE_BYTES]);
        self.frame(nonce, message)
    }
    fn frame(&self, nonce: [u8; NONCE_BYTES], message: &[u8]) -> Result<String> {
        let payload = Payload {
            msg: message,
            aad: self.purpose,
        };
        let sealed = self.cipher.encrypt(&Nonce::from(nonce), payload);
        let sealed = sealed.map_err(|_| Fault::internal("A secret could not be sealed."))?;
        let mut frame = nonce.to_vec();
        frame.extend_from_slice(&sealed);
        Ok(URL_SAFE_NO_PAD.encode(frame))
    }

    /// None for anything that was not sealed here, for this purpose, and spelled like this.
    pub fn open(&self, sealed: &str) -> Option<Vec<u8>> {
        // The strict decoder refuses nonzero trailing bits: only the spelling we issued passes.
        let frame = URL_SAFE_NO_PAD.decode(sealed).ok()?;
        let (nonce, sealed) = frame.split_at_checked(NONCE_BYTES)?;
        let payload = Payload {
            msg: sealed,
            aad: self.purpose,
        };
        self.cipher.decrypt(nonce.try_into().ok()?, payload).ok()
    }
}

/// Issue #3529: the token is stateless. The login key travels inside it, sealed under a key only
/// the server holds, so rotating a team's key revokes every token issued for the old one.
pub struct PortalSessionSealer {
    sealer: Sealer,
    /// What every token of this host begins with.
    prefix: String,
}

/// Recognises the format only; it says nothing about authenticity.
pub fn is_portal_session_token(value: &str) -> bool {
    value.starts_with(PREFIX)
}

fn url_safe(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

impl PortalSessionSealer {
    /// `secret` must carry at least 256 bits of entropy; the host checks its key file.
    pub fn new(secret: &str, tenant: Option<&str>) -> Result<Self> {
        let tenant = tenant.map(|tenant| format!("{tenant}-"));
        Ok(Self {
            sealer: Sealer::new(secret, PURPOSE)?,
            prefix: format!("{PREFIX}{}", tenant.unwrap_or_default()),
        })
    }

    pub fn seal(&self, platform: &dyn Platform, key: &str, now: i64) -> Result<(String, i64)> {
        if !(1..=64).contains(&key.len()) || !url_safe(key) {
            return Err(Fault::internal("Unsupported team login key format."));
        }
        self.until(platform, key, now + PORTAL_SESSION_TTL_MS)
    }

    /// Only the entrance may exchange this for another twelve-hour session.
    pub(crate) fn remember_person(
        &self,
        platform: &dyn Platform,
        event: &str,
        person: &str,
        until: i64,
    ) -> Result<String> {
        let key = format!("back_{event}{person}");
        self.until(platform, &key, until).map(|(token, _)| token)
    }

    fn until(&self, platform: &dyn Platform, key: &str, expires_at: i64) -> Result<(String, i64)> {
        let mut message = expires_at.to_be_bytes().to_vec();
        message.extend_from_slice(key.as_bytes());
        let sealed = self.sealer.seal(platform, &message)?;
        Ok((format!("{}{sealed}", self.prefix), expires_at))
    }

    pub fn open(&self, token: &str, now: i64) -> PortalSession {
        self.open_frame(token, now)
            .unwrap_or(PortalSession::Invalid)
    }

    fn open_frame(&self, token: &str, now: i64) -> Option<PortalSession> {
        let encoded = token.strip_prefix(&self.prefix)?;
        if !(50..=134).contains(&encoded.len()) || !url_safe(encoded) {
            return None;
        }
        let message = self.sealer.open(encoded)?;
        let (expiry, key) = message.split_at_checked(EXPIRY_BYTES)?;
        if key.is_empty() {
            return None;
        }
        let expires = u64::from_be_bytes(expiry.try_into().ok()?);
        if expires <= u64::try_from(now).ok()? {
            return Some(PortalSession::Expired);
        }
        Some(PortalSession::Active {
            login_key: String::from_utf8(key.to_vec()).ok()?,
        })
    }
}

/// Operations of one key run one at a time, in arrival order; other keys are unaffected.
#[derive(Default)]
pub struct SerialQueue {
    tails: RefCell<HashMap<String, Rc<tokio::sync::Mutex<()>>>>,
}

impl SerialQueue {
    pub async fn run<T>(&self, key: &str, operation: impl Future<Output = T>) -> T {
        let lock = Rc::clone(self.tails.borrow_mut().entry(key.to_owned()).or_default());
        let result = {
            let _turn = lock.lock().await;
            operation.await
        };
        // This call and the map hold the last two references once nobody else is waiting.
        if Rc::strong_count(&lock) == 2 {
            self.tails.borrow_mut().remove(key);
        }
        result
    }
}
