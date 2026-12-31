//! Who may use one organization of a shared service, as its rows say it: the people, what they
//! were invited to, their sessions, and what was done by whom.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::{SqlValue, integer, text};
use crate::error::{Result, refuse, refuse_as};
use crate::front::Role;
use crate::js::{hex, sha256_hex};
use crate::store::{HostStore, OrganizerRole, encode};
use crate::{bail, params};

/// What the cookie of a signed-in member begins with. It is never sent as a bearer token.
const SESSION_PREFIX: &str = "tcms1.";
/// A person who signs in on more devices than this is signed out on the longest unused one.
const SESSIONS: i64 = 8;
/// How many entries a row of the history holds, and how many rows there are. Every process reads
/// all rows of an organization, so the history neither grows without end nor has a row for each.
const RECORDED: usize = 100;
const RECORDS: i64 = 100;
/// The table of the history. Its rows only grow until the oldest are dropped.
pub const HISTORY: &str = "host_audit";

/// Computed from what the organization's provider calls a person. It says nothing outside this
/// organization, and nothing to whoever reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MemberId([u8; 16]);

impl MemberId {
    pub fn new(digest: [u8; 32]) -> Self {
        let mut id = [0; 16];
        id.copy_from_slice(&digest[..16]);
        Self(id)
    }
    pub fn parse(value: &str) -> Option<Self> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        let mut id = [0; 16];
        if value.len() != 32 {
            return None;
        }
        for (slot, pair) in id.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
            *slot = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Some(Self(id))
    }
}

impl fmt::Display for MemberId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&hex(&self.0))
    }
}
impl fmt::Debug for MemberId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{self}")
    }
}

/// A team that a member plays for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Place {
    pub event_id: String,
    pub team_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Member {
    pub member_id: String,
    /// What whoever invited them wrote down to recognize them. Often nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<OrganizerRole>,
    pub teams: Vec<Place>,
    /// Event membership before or independently of a team assignment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrances: Vec<String>,
    pub created_at: i64,
    pub signed_in_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
    /// When the last credential that a cloud issued for them ends. Nobody here can end it sooner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud_access_until: Option<i64>,
}

impl Member {
    pub fn plays_for(&self, team_id: &str) -> bool {
        self.teams.iter().any(|place| place.team_id == team_id)
    }
    /// What this door is for.
    pub fn may_enter(&self, door: Role) -> bool {
        self.revoked_at.is_none()
            && match door {
                Role::Admin => self.role.is_some(),
                Role::Participant => !self.teams.is_empty() || !self.entrances.is_empty(),
            }
    }
}

/// The right to become a member with a role, or in a team, once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invitation {
    pub invitation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<OrganizerRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    pub invited_by: String,
    pub created_at: i64,
    pub expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
}

impl Invitation {
    pub fn open(&self, now: i64) -> bool {
        self.used_by.is_none() && self.revoked_at.is_none() && now < self.expires_at
    }
}

/// Only the holder of the code knows it.
pub fn invitation_id(code: &str) -> String {
    sha256_hex(code)[..32].to_owned()
}

/// Recognises the format only; it says nothing about authenticity.
pub fn is_member_session(token: &str) -> bool {
    token.starts_with(SESSION_PREFIX)
}

/// The secret of a new session or invitation, which names its organization.
pub fn member_session_token(credential: &str) -> String {
    format!("{SESSION_PREFIX}{credential}")
}

/// Whoever holds a session, as the rows are now.
#[derive(Debug, Clone)]
pub struct MemberSession {
    pub id: MemberId,
    pub member: Member,
    /// The team they chose to play for, if they still belong to it.
    pub team_id: Option<String>,
    pub expires: i64,
}

fn signed_out() -> crate::error::Fault {
    refuse_as(
        401,
        "Your session has ended. Sign in again.",
        "session_expired",
    )
}

/// Not a wrong credential: this person is known and has no right.
pub(crate) fn no_membership() -> crate::error::Fault {
    refuse_as(
        403,
        "You have no access here. Ask the organizers for an invitation.",
        "no_membership",
    )
}

impl HostStore {
    pub fn member(&self, id: MemberId) -> Result<Option<Member>> {
        let select = "SELECT body FROM host_members WHERE id=?";
        Ok(self.bodies(select, params![id.to_string()])?.pop())
    }
    pub fn members(&self) -> Result<Vec<Member>> {
        self.bodies("SELECT body FROM host_members ORDER BY id", &[])
    }
    pub fn put_member(&self, member: &Member) -> Result<()> {
        self.run(
            "INSERT INTO host_members(id,body) VALUES (?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![&member.member_id, encode(member)?],
        )
    }

    pub fn invitation(&self, id: &str) -> Result<Option<Invitation>> {
        let select = "SELECT body FROM host_invitations WHERE id=?";
        Ok(self.bodies(select, params![id])?.pop())
    }
    pub fn invitations(&self) -> Result<Vec<Invitation>> {
        self.bodies("SELECT body FROM host_invitations ORDER BY id", &[])
    }
    pub fn put_invitation(&self, invitation: &Invitation) -> Result<()> {
        self.run(
            "INSERT INTO host_invitations(id,body) VALUES (?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![&invitation.invitation_id, encode(invitation)?],
        )
    }
    pub fn delete_invitation(&self, id: &str) -> Result<()> {
        self.run("DELETE FROM host_invitations WHERE id=?", params![id])
    }

    pub(crate) fn add_member_session(
        &self,
        token: &str,
        door: Role,
        member: &Member,
        team_id: Option<&str>,
        (now, expires): (i64, i64),
    ) -> Result<()> {
        self.run(
            "DELETE FROM host_member_sessions WHERE expires<=?",
            params![now],
        )?;
        let team_id = team_id.map_or(SqlValue::Null, SqlValue::from);
        self.run(
            "INSERT INTO host_member_sessions(token_hash,member_id,door,team_id,started,expires) VALUES (?,?,?,?,?,?)",
            params![sha256_hex(token), &member.member_id, door.as_str(), team_id, now, expires],
        )?;
        self.run(
            "DELETE FROM host_member_sessions WHERE token_hash IN (SELECT token_hash FROM host_member_sessions WHERE member_id=? AND door=? ORDER BY started DESC, token_hash LIMIT -1 OFFSET ?)",
            params![&member.member_id, door.as_str(), SESSIONS],
        )
    }
    /// Whose session this is. Nothing about them is remembered in the session, so that whatever
    /// was withdrawn is refused with their next request.
    pub fn member_session(&self, token: &str, door: Role, now: i64) -> Result<MemberSession> {
        let row = self.first(
            "SELECT member_id,team_id,expires FROM host_member_sessions WHERE token_hash=? AND door=?",
            params![sha256_hex(token), door.as_str()],
        )?;
        let row = row.ok_or_else(signed_out)?;
        let expires = integer(&row, 2)?;
        let id = MemberId::parse(text(&row, 0)?).filter(|_| expires > now);
        let id = id.ok_or_else(signed_out)?;
        let member = self.member(id)?.filter(|member| member.may_enter(door));
        let member = member.ok_or_else(no_membership)?;
        let team_id = text(&row, 1).ok().filter(|team| member.plays_for(team));
        Ok(MemberSession {
            id,
            team_id: team_id.map(str::to_owned),
            member,
            expires,
        })
    }
    pub(crate) fn choose_team(&self, token: &str, team_id: &str) -> Result<()> {
        self.run(
            "UPDATE host_member_sessions SET team_id=? WHERE token_hash=?",
            params![team_id, sha256_hex(token)],
        )
    }
    pub fn end_member_session(&self, token: &str) -> Result<()> {
        self.run(
            "DELETE FROM host_member_sessions WHERE token_hash=?",
            params![sha256_hex(token)],
        )
    }
    pub(crate) fn end_member_sessions(&self, id: MemberId) -> Result<()> {
        self.run(
            "DELETE FROM host_member_sessions WHERE member_id=?",
            params![id.to_string()],
        )
    }

    pub(crate) fn end_all_member_sessions(&self) -> Result<()> {
        self.run("DELETE FROM host_member_sessions", &[])
    }

    pub(crate) fn organizing_member(
        &self,
        token: &str,
        now: i64,
    ) -> Result<(MemberId, OrganizerRole)> {
        // Only a shared service has members at all.
        if !self.refers() {
            return Err(refuse(401, "Host session expired or invalid."));
        }
        let session = self.member_session(token, Role::Admin, now)?;
        let role = session.member.role.ok_or_else(no_membership)?;
        Ok((session.id, role))
    }

    /// Writes down what was done. The latest [`RECORDED`] × [`RECORDS`] entries are kept.
    pub(crate) fn record(&self, entry: Value) -> Result<()> {
        let last = "SELECT id,body FROM host_audit ORDER BY id DESC LIMIT 1";
        let last = self.first(last, &[])?;
        let (mut id, mut entries) = match &last {
            Some(row) => (
                integer(row, 0)?,
                serde_json::from_str::<Vec<Value>>(text(row, 1)?)?,
            ),
            None => (1, Vec::new()),
        };
        if entries.len() >= RECORDED {
            id += 1;
            entries.clear();
            let old = "DELETE FROM host_audit WHERE id<=?";
            self.run(old, params![id - RECORDS])?;
        }
        entries.push(entry);
        self.run(
            "INSERT INTO host_audit(id,body) VALUES (?,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![id, encode(&entries)?],
        )
    }
    /// The entries of one row, the latest first, and which row has earlier ones.
    pub fn recorded(&self, before: Option<i64>) -> Result<(Vec<Value>, Option<i64>)> {
        let row = self.first(
            "SELECT id,body FROM host_audit WHERE id<? ORDER BY id DESC LIMIT 1",
            params![before.unwrap_or(i64::MAX)],
        )?;
        let Some(row) = row else {
            return Ok((Vec::new(), None));
        };
        let id = integer(&row, 0)?;
        let mut entries: Vec<Value> = serde_json::from_str(text(&row, 1)?)?;
        entries.reverse();
        let earlier = "SELECT 1 FROM host_audit WHERE id<? LIMIT 1";
        let earlier = self.first(earlier, params![id])?.map(|_| id);
        Ok((entries, earlier))
    }
}

/// A label that people may read: one line, not too long.
pub(crate) fn label(value: Option<String>) -> Result<Option<String>> {
    let value = value.map(|value| value.trim().to_owned());
    let value = value.filter(|value| !value.is_empty());
    if value
        .as_ref()
        .is_some_and(|value| value.chars().count() > 80 || value.chars().any(char::is_control))
    {
        bail!(400, "A label has at most 80 characters on one line.");
    }
    Ok(value)
}
