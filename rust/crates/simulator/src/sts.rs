//! Security Token Service: who the caller is, and sessions of the roles that trust them.

use std::collections::BTreeMap;

use tenkacloud_core::js::{hex, iso, same_digest};
use tenkacloud_https::message::Response;
use tenkacloud_https::sigv4::Credentials;

use crate::access::{ACCOUNT, Call, Caller};
use crate::cloudformation::beside;
use crate::iam::{self, Role};
use crate::policy::Policy;
use crate::refusal::{Answer, refuse};
use crate::store::Documents;
use crate::xml::{Form, element, response};

const MAX_SESSIONS: usize = 10_000;
const SECOND_MS: i64 = 1000;
/// How long an ended session is still told apart from one that never was.
const REMEMBERED_MS: i64 = 60 * 60 * SECOND_MS;

pub(crate) struct Session {
    pub secret: String,
    token: String,
    role: String,
    /// A role that is created anew under the same name has another one.
    role_id: String,
    name: String,
    expires: i64,
}

/// Kept in memory only: a restart ends every session.
#[derive(Default)]
pub(crate) struct Sessions(BTreeMap<String, Session>);

impl Sessions {
    pub fn find(&self, key: &str, token: &str) -> Option<&Session> {
        let session = self.0.get(key);
        session.filter(|session| same_digest(&session.token, token))
    }
    pub fn caller(&self, key: &str, documents: &Documents<'_>, now: i64) -> Answer<Caller> {
        match self.0.get(key) {
            Some(session) => session.caller(key, documents, now),
            None => refuse!(403, "ExpiredToken", "The session has ended."),
        }
    }
    /// Whoever has these credentials.
    pub fn holder(
        &self,
        credentials: &Credentials,
        documents: &Documents<'_>,
        now: i64,
    ) -> Answer<Caller> {
        let key = &credentials.access_key_id;
        let session = self.find(
            key,
            credentials.session_token.as_deref().unwrap_or_default(),
        );
        match session.filter(|one| same_digest(&one.secret, &credentials.secret_access_key)) {
            Some(session) => session.caller(key, documents, now),
            None => refuse!(
                403,
                "InvalidClientTokenId",
                "The credentials are not valid."
            ),
        }
    }
}

impl Session {
    /// Reads the role again: what it may do now is what counts.
    pub fn caller(&self, key: &str, documents: &Documents<'_>, now: i64) -> Answer<Caller> {
        let role = iam::role(documents, &self.role)?;
        let role = role.filter(|role| role.id == self.role_id && now < self.expires);
        let Some(role) = role else {
            refuse!(
                403,
                "ExpiredToken",
                "The session has ended: its time is over or its role is gone."
            );
        };
        Ok(Caller {
            session: Some((key.to_owned(), self.expires)),
            ..acting(documents, &role, &self.name)?
        })
    }
}

/// Someone with the rights of the role.
fn acting(documents: &Documents<'_>, role: &Role, name: &str) -> Answer<Caller> {
    let mut policy = Policy::default();
    for document in &role.policies {
        policy.add(document)?;
    }
    Ok(Caller {
        account: ACCOUNT,
        arn: arn(&role.name, name),
        user_id: format!("{}:{name}", role.id),
        policy: Some(policy),
        others: beside(documents, &role.name)?,
        session: None,
    })
}

/// A service in a role, whose ARN is given; nobody when the role is gone or does not trust it.
pub(crate) fn service(
    documents: &Documents<'_>,
    role: &str,
    service: &str,
    name: &str,
) -> Answer<Option<Caller>> {
    let role = role.strip_prefix(&iam::role_arn(""));
    let role = role.map(|role| iam::role(documents, role)).transpose()?;
    match role.flatten() {
        Some(role) if iam::trusts(&role.trust, &[service], None)? => {
            Ok(Some(acting(documents, &role, name)?))
        }
        _ => Ok(None),
    }
}

fn arn(role: &str, session: &str) -> String {
    format!("arn:aws:sts::{ACCOUNT}:assumed-role/{role}/{session}")
}

fn made_of(text: &str, length: std::ops::RangeInclusive<usize>, others: &str) -> bool {
    let known = |character: char| character.is_ascii_alphanumeric() || others.contains(character);
    length.contains(&text.len()) && text.chars().all(known)
}

pub(crate) fn answer(
    call: &Call<'_>,
    form: &Form,
    sessions: &mut Sessions,
    documents: &Documents<'_>,
) -> Answer<Response> {
    let action = form.text("Action");
    let result = match action {
        "GetCallerIdentity" => {
            form.only(&[])?;
            let caller = call.caller;
            element("UserId", &caller.user_id)
                + &element("Account", caller.account)
                + &element("Arn", &caller.arn)
        }
        "AssumeRole" => assume(call, form, sessions, documents)?,
        _ => refuse!(501, "NotImplemented", "This Simulator has no sts:{action}."),
    };
    let namespace = "https://sts.amazonaws.com/doc/2011-06-15/";
    Ok(response(namespace, action, &result))
}

fn assume(
    call: &Call<'_>,
    form: &Form,
    sessions: &mut Sessions,
    documents: &Documents<'_>,
) -> Answer<String> {
    form.only(&[
        "RoleArn",
        "RoleSessionName",
        "DurationSeconds",
        "ExternalId",
    ])?;
    let (arn_of_role, name) = (form.text("RoleArn"), form.text("RoleSessionName"));
    if !made_of(name, 2..=64, "_+=,.@-") {
        refuse!(
            400,
            "ValidationError",
            "RoleSessionName has 2 to 64 letters, digits or _+=,.@-."
        );
    }
    let external_id = form.get("ExternalId");
    if external_id.is_some_and(|id| !made_of(id, 2..=1224, "_+=,.@:/-")) {
        refuse!(
            400,
            "ValidationError",
            "ExternalId has 2 to 1224 letters, digits or _+=,.@:/-."
        );
    }
    let seconds = form
        .get("DurationSeconds")
        .map_or(Ok(3600), str::parse::<i64>);
    let Some(seconds) = seconds
        .ok()
        .filter(|seconds| (900..=43_200).contains(seconds))
    else {
        refuse!(
            400,
            "ValidationError",
            "DurationSeconds is from 900 to 43200."
        );
    };
    // Nobody learns from the refusal whether the role exists.
    let role = arn_of_role.strip_prefix(&iam::role_arn(""));
    let role = role.map(|name| iam::role(documents, name)).transpose()?;
    let account = format!("arn:aws:iam::{}:root", call.caller.account);
    // Whoever trusts a role trusts all its sessions.
    let own_role = call.caller.arn.split_once(":assumed-role/");
    let own_role = own_role.and_then(|(_, session)| session.split('/').next());
    let own_role = own_role.map_or_else(|| account.clone(), iam::role_arn);
    let names = [call.caller.account, &account, &call.caller.arn, &own_role];
    let trusting = |role: &Role| iam::trusts(&role.trust, &names, external_id);
    let trusting = match role.flatten() {
        Some(role) if trusting(&role)? && call.caller.may("sts:AssumeRole", arn_of_role) => role,
        _ => refuse!(
            403,
            "AccessDenied",
            "User: {} is not authorized to perform: sts:AssumeRole on resource: {arn_of_role}",
            call.caller.arn
        ),
    };
    let longest = match call.caller.session {
        Some(_) => trusting.max_session_seconds.min(3600),
        None => trusting.max_session_seconds,
    };
    if seconds > longest {
        refuse!(
            400,
            "ValidationError",
            "DurationSeconds exceeds the {longest} of this role."
        );
    }
    sessions
        .0
        .retain(|_, session| call.now < session.expires + REMEMBERED_MS);
    if sessions.0.len() >= MAX_SESSIONS {
        refuse!(429, "Throttling", "Too many sessions are open.");
    }
    let random = |bytes: &mut [u8]| {
        call.platform.random(bytes);
        hex(bytes)
    };
    let key = format!("TCSIMASIA{}", random(&mut [0; 16]).to_uppercase());
    let session = Session {
        secret: random(&mut [0; 32]),
        token: random(&mut [0; 32]),
        role_id: trusting.id,
        role: trusting.name,
        name: name.to_owned(),
        expires: call.now + seconds * SECOND_MS,
    };
    let credentials = element("AccessKeyId", &key)
        + &element("SecretAccessKey", &session.secret)
        + &element("SessionToken", &session.token)
        + &element("Expiration", &iso(session.expires));
    let user = element("AssumedRoleId", &format!("{}:{name}", session.role_id))
        + &element("Arn", &arn(&session.role, name));
    sessions.0.insert(key, session);
    Ok(format!(
        "<Credentials>{credentials}</Credentials><AssumedRoleUser>{user}</AssumedRoleUser>"
    ))
}
