//! Who sent a request, and what they may do.

use tenkacloud_core::js::{encode_uri_component, hex, parse_date, same_digest, sha256_hex};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::Request;
use tenkacloud_https::sigv4::Signable;

use crate::machines::Machines;
use crate::policy::{Decision, Facts, Policy};
use crate::refusal::{Answer, Refusal, refuse};
use crate::store::Documents;
use crate::sts::Sessions;

pub(crate) const REGIONS: [&str; 4] = ["us-east-1", "us-west-2", "ap-northeast-1", "eu-west-1"];
/// The account that holds everything here.
pub(crate) const ACCOUNT: &str = "000000000000";
/// The operator's own account, which roles trust as they trust a real one.
const OPERATOR_ACCOUNT: &str = "999999999999";
const OPERATOR_KEY: &str = "TCSIMOPERATOR";
const CLOCK_DIFFERENCE_MS: i64 = 5 * 60 * 1000;

pub(crate) struct Caller {
    pub account: &'static str,
    pub arn: String,
    pub user_id: String,
    /// `None` for the operator, who may do everything.
    pub policy: Option<Policy>,
    /// The names of what belongs to other teams.
    pub others: Vec<String>,
    /// For a role session, its access key and its end.
    pub session: Option<(String, i64)>,
}

impl Caller {
    pub fn operator() -> Self {
        Self {
            account: OPERATOR_ACCOUNT,
            arn: format!("arn:aws:iam::{OPERATOR_ACCOUNT}:root"),
            user_id: OPERATOR_ACCOUNT.to_owned(),
            policy: None,
            others: Vec::new(),
            session: None,
        }
    }
    /// A problem gives each team an account of its own. Here the teams share one, so their roles do
    /// not reach each other, however much a policy allows.
    pub fn reaches(&self, resource: &str) -> bool {
        !self.others.iter().any(|other| {
            let before = resource.strip_suffix(&**other);
            before.is_some_and(|before| other.starts_with('/') || before.ends_with([':', '/']))
        })
    }
    pub fn may(&self, action: &str, resource: &str) -> bool {
        self.check(action, resource).is_ok()
    }
    pub fn check(&self, action: &str, resource: &str) -> Answer<()> {
        self.check_with(action, resource, Facts::new())
    }
    /// `facts` are about the resource. What there is to know about the caller is added.
    pub fn check_with(&self, action: &str, resource: &str, mut facts: Facts) -> Answer<()> {
        let Some(policy) = &self.policy else {
            return Ok(());
        };
        facts.insert("aws:userid".to_owned(), self.user_id.clone());
        let reason = match policy.decide(action, resource, &facts) {
            Decision::Allowed if self.reaches(resource) => return Ok(()),
            // What AWS says about another account.
            Decision::Allowed => {
                format!("because no resource-based policy allows the {action} action")
            }
            Decision::Implicit => {
                format!("because no identity-based policy allows the {action} action")
            }
            Decision::Explicit => "with an explicit deny in an identity-based policy".to_owned(),
        };
        refuse!(
            403,
            "AccessDenied",
            "User: {} is not authorized to perform: {action} on resource: {resource} {reason}",
            self.arn
        )
    }
}

/// One request to a service, by someone who is known.
pub(crate) struct Call<'a> {
    pub caller: &'a Caller,
    pub region: &'a str,
    pub now: i64,
    pub platform: &'a dyn Platform,
    /// `None` where no machine can run.
    pub machines: Option<&'a dyn Machines>,
}

pub(crate) fn uuid(platform: &dyn Platform) -> String {
    let mut bytes = [0; 16];
    platform.random(&mut bytes);
    let digits = hex(&bytes);
    let [a, b, c, d, e] = [0..8, 8..12, 12..16, 16..20, 20..32].map(|part| &digits[part]);
    format!("{a}-{b}-{c}-{d}-{e}")
}

/// What an `Authorization` header says.
struct Claim<'a> {
    key: &'a str,
    day: &'a str,
    region: &'a str,
    service: &'a str,
    signed_headers: &'a str,
    signature: &'a str,
}

impl<'a> Claim<'a> {
    fn read(header: &'a str) -> Option<Self> {
        let parts = header.strip_prefix("AWS4-HMAC-SHA256 ")?;
        let part = |name: &str| {
            let mut parts = parts.split(',').map(str::trim);
            parts.find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
        };
        let credential: Vec<&str> = part("Credential")?.split('/').collect();
        let [key, day, region, service, "aws4_request"] = credential[..] else {
            return None;
        };
        Some(Self {
            key,
            day,
            region,
            service,
            signed_headers: part("SignedHeaders")?,
            signature: part("Signature")?,
        })
    }
}

/// Unix milliseconds of `YYYYMMDDTHHMMSSZ`.
fn time(stamp: &str) -> Option<i64> {
    let digits = |from: usize, to: usize| {
        let part = stamp.get(from..to)?;
        part.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then_some(part)
    };
    let whole = stamp.len() == 16 && stamp.as_bytes()[8] == b'T' && stamp.ends_with('Z');
    let (year, month, day) = (digits(0, 4)?, digits(4, 6)?, digits(6, 8)?);
    let (hour, minute, second) = (digits(9, 11)?, digits(11, 13)?, digits(13, 15)?);
    parse_date(&format!("{year}-{month}-{day}T{hour}:{minute}:{second}Z")).filter(|_| whole)
}

fn unknown() -> Refusal {
    Refusal::new(
        403,
        "InvalidClientTokenId",
        "The credentials or the signature are not valid on this Simulator.",
    )
}

/// The one value of a header, or nothing when it is missing or ambiguous.
fn only<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    let mut values = request
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name));
    let (_, value) = values.next()?;
    values.next().is_none().then_some(value.as_str())
}

/// The path as a signature covers it: escaped once more than it was sent.
fn canonical_path(path: &str) -> String {
    let parts: Vec<String> = path.split('/').map(encode_uri_component).collect();
    parts.join("/")
}

/// The query in the order of its names.
fn canonical_query(query: &str) -> String {
    let pair = |part| str::split_once(part, '=').unwrap_or((part, ""));
    let parts = query.split('&').filter(|part| !part.is_empty());
    let mut pairs: Vec<(&str, &str)> = parts.map(pair).collect();
    pairs.sort_unstable();
    let parts: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    parts.join("&")
}

/// Whoever signed the request, with the region and the service it is for.
pub(crate) fn authenticate<'a>(
    request: &'a Request,
    operator_token: &str,
    sessions: &Sessions,
    documents: &Documents<'_>,
    now: i64,
) -> Answer<(Caller, &'a str, &'a str)> {
    let claim = only(request, "authorization").and_then(Claim::read);
    let claim = claim.ok_or_else(unknown)?;
    let stamp = only(request, "x-amz-date").ok_or_else(unknown)?;
    let current = time(stamp).is_some_and(|at| (now - at).abs() <= CLOCK_DIFFERENCE_MS);
    if !current || !stamp.starts_with(claim.day) || claim.day.len() != 8 {
        refuse!(
            403,
            "SignatureDoesNotMatch",
            "The signature is not from the last five minutes. Check the clock of this computer."
        );
    }
    let names: Vec<&str> = claim.signed_headers.split(';').collect();
    let sorted = names.is_sorted_by(|left, right| left < right);
    let covered = ["host", "x-amz-date"]
        .into_iter()
        .chain(
            ["x-amz-security-token", "x-amz-target"]
                .into_iter()
                .filter(|name| {
                    let mut headers = request.headers.iter();
                    headers.any(|(key, _)| key.eq_ignore_ascii_case(name))
                }),
        )
        .all(|name| names.contains(&name));
    if !sorted || !covered || !REGIONS.contains(&claim.region) {
        return Err(unknown());
    }
    let header = |name: &&str| Some(((*name).to_owned(), only(request, name)?.to_owned()));
    let headers: Option<Vec<(String, String)>> = names.iter().map(header).collect();
    let signable = Signable {
        method: request.method,
        path: &canonical_path(request.url.path()),
        query: &canonical_query(request.url.query().unwrap_or_default()),
        headers: &headers.ok_or_else(unknown)?,
        digest: &sha256_hex(&request.body),
        stamp,
        region: claim.region,
        service: claim.service,
    };
    let token = only(request, "x-amz-security-token");
    let (secret, session) = match (claim.key, token) {
        (OPERATOR_KEY, None) => (operator_token, None),
        (key, Some(token)) => {
            let session = sessions.find(key, token).ok_or_else(unknown)?;
            (session.secret.as_str(), Some((key, session)))
        }
        _ => return Err(unknown()),
    };
    if !same_digest(&signable.signature(secret)?, claim.signature) {
        return Err(unknown());
    }
    let caller = match session {
        Some((key, session)) => session.caller(key, documents, now)?,
        None => Caller::operator(),
    };
    Ok((caller, claim.region, claim.service))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_is_a_time() {
        assert_eq!(time("20260930T000000Z"), Some(1_790_726_400_000));
        for wrong in [
            "",
            "20260930T000000",
            "2026-09-30T00:00Z",
            "20260930 000000Z",
            "20261330T000000Z",
        ] {
            assert_eq!(time(wrong), None, "{wrong}");
        }
    }
}
