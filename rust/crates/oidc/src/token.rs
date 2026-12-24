//! Signed tokens and the keys that they are checked with.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};
use rsa::{BoxedUint, PublicKey};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;

/// How far the clocks of a provider and of this service may differ.
const LEEWAY_S: i64 = 60;
/// Longer than any token that is asked for here.
const MAX_TOKEN: usize = 16 * 1024;

/// Why a token was not accepted. For the operator's log; it never contains the token.
#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    Malformed,
    /// Neither RS256 nor ES256. `none` and shared secrets are such ones.
    Algorithm,
    /// Signed with a key that the provider does not publish, or no longer.
    UnknownKey,
    Signature,
    Issuer,
    Audience,
    Expired,
    Nonce,
    Subject,
}

impl Rejection {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Malformed => "it is malformed",
            Self::Algorithm => "its algorithm is not supported",
            Self::UnknownKey => "it is signed with an unknown key",
            Self::Signature => "its signature is wrong",
            Self::Issuer => "another issuer made it",
            Self::Audience => "it is for another application",
            Self::Expired => "it is not valid at this time",
            Self::Nonce => "it answers another attempt to sign in",
            Self::Subject => "it names nobody",
        }
    }
}

enum Key {
    Rsa(PublicKey),
    P256(VerifyingKey),
}

/// What a provider publishes at its `jwks_uri`.
pub struct KeySet(Vec<(Option<String>, Key)>);

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    n: Option<String>,
    e: Option<String>,
    crv: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

fn bytes(value: Option<&String>) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(value?.trim_end_matches('=')).ok()
}

impl Key {
    /// None for a key of another kind, for another use, or too weak to trust.
    fn read(jwk: &Jwk) -> Option<Self> {
        if jwk.usage.as_deref().is_some_and(|usage| usage != "sig") {
            return None;
        }
        match (&*jwk.kty, jwk.crv.as_deref()) {
            ("RSA", _) => {
                let number = |value| {
                    let value = bytes(value)?;
                    Some(BoxedUint::from_be_slice_vartime(&value))
                };
                let modulus = number(jwk.n.as_ref())?;
                if modulus.bit_width() < 2048 {
                    return None;
                }
                PublicKey::new(modulus, number(jwk.e.as_ref())?)
                    .ok()
                    .map(Self::Rsa)
            }
            ("EC", Some("P-256")) => {
                let (x, y) = (bytes(jwk.x.as_ref())?, bytes(jwk.y.as_ref())?);
                if x.len() != 32 || y.len() != 32 {
                    return None;
                }
                let point = [&[4][..], &x, &y].concat();
                VerifyingKey::from_sec1_bytes(&point).ok().map(Self::P256)
            }
            _ => None,
        }
    }

    fn verify(&self, algorithm: &str, message: &[u8], signature: &[u8]) -> Result<(), Rejection> {
        let valid = match (self, algorithm) {
            (Self::Rsa(key), "RS256") => key.pkcs1v15_verify::<Sha256>(message, signature).is_ok(),
            (Self::P256(key), "ES256") => Signature::from_slice(signature)
                .is_ok_and(|signature| key.verify(message, &signature).is_ok()),
            // A key is only good for the algorithm it was made for.
            _ => return Err(Rejection::UnknownKey),
        };
        if valid {
            Ok(())
        } else {
            Err(Rejection::Signature)
        }
    }
}

/// What a genuine token says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// Empty for what is no person, such as a service token of Access.
    pub subject: String,
    /// Milliseconds.
    pub until: i64,
}

/// Whom a token has to be from and for.
pub struct Expected<'a> {
    pub issuer: &'a str,
    pub audience: &'a str,
    /// What the attempt that it answers was begun with.
    pub nonce: Option<&'a str>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
}

#[derive(Deserialize)]
struct Payload {
    iss: String,
    #[serde(default)]
    aud: Value,
    azp: Option<String>,
    exp: f64,
    nbf: Option<f64>,
    iat: Option<f64>,
    nonce: Option<String>,
    sub: Option<String>,
}

fn part<T: for<'de> Deserialize<'de>>(encoded: &str) -> Result<T, Rejection> {
    let decoded = URL_SAFE_NO_PAD.decode(encoded);
    let decoded = decoded.map_err(|_| Rejection::Malformed)?;
    serde_json::from_slice(&decoded).map_err(|_| Rejection::Malformed)
}

impl KeySet {
    /// Keys that cannot be used here are left out: a provider may publish others beside its own.
    pub fn read(published: &Value) -> Self {
        let keys = published["keys"].as_array().into_iter().flatten();
        let keys = keys.filter_map(|key| {
            let jwk = Jwk::deserialize(key).ok()?;
            let read = Key::read(&jwk)?;
            Some((jwk.kid, read))
        });
        Self(keys.collect())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn key(&self, kid: Option<&str>) -> Result<&Key, Rejection> {
        let mut found = match kid {
            Some(_) => self
                .0
                .iter()
                .filter(|(name, _)| name.as_deref() == kid)
                .collect(),
            None => self.0.iter().collect::<Vec<_>>(),
        };
        // Without a name there must be no choice.
        match (found.pop(), found.is_empty()) {
            (Some((_, key)), true) => Ok(key),
            _ => Err(Rejection::UnknownKey),
        }
    }

    /// What a token says that is genuine, for this audience, and valid at `now` (milliseconds).
    pub fn verify(
        &self,
        token: &str,
        expected: &Expected<'_>,
        now: i64,
    ) -> Result<Verified, Rejection> {
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Rejection::Malformed);
        };
        if token.len() > MAX_TOKEN {
            return Err(Rejection::Malformed);
        }
        let named: Header = part(header)?;
        if !["RS256", "ES256"].contains(&&*named.alg) {
            return Err(Rejection::Algorithm);
        }
        let key = self.key(named.kid.as_deref())?;
        let decoded = URL_SAFE_NO_PAD.decode(signature);
        let decoded = decoded.map_err(|_| Rejection::Malformed)?;
        let signed = &token[..header.len() + 1 + payload.len()];
        key.verify(&named.alg, signed.as_bytes(), &decoded)?;

        let claims: Payload = part(payload)?;
        if claims.iss != expected.issuer {
            return Err(Rejection::Issuer);
        }
        let ours = |audience: &Value| audience == expected.audience;
        let (addressed, several) = match &claims.aud {
            Value::Array(audiences) => (audiences.iter().any(ours), audiences.len() > 1),
            one => (ours(one), false),
        };
        let party = claims.azp.as_deref();
        // With several audiences the token says whom it was issued to.
        let issued = party.is_none_or(|party| party == expected.audience);
        let ambiguous = several && party.is_none() && expected.nonce.is_some();
        if !addressed || !issued || ambiguous {
            return Err(Rejection::Audience);
        }
        let (now, leeway) = (now as f64 / 1000.0, LEEWAY_S as f64);
        let begun = |at: Option<f64>| at.is_none_or(|at| at <= now + leeway);
        if claims.exp + leeway <= now || !begun(claims.nbf) || !begun(claims.iat) {
            return Err(Rejection::Expired);
        }
        if expected.nonce.is_some() && claims.nonce.as_deref() != expected.nonce {
            return Err(Rejection::Nonce);
        }
        Ok(Verified {
            subject: claims.sub.unwrap_or_default(),
            until: (claims.exp * 1000.0) as i64,
        })
    }
}
