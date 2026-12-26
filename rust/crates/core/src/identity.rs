//! Signing in to one organization of a shared service with the organization's own identity
//! provider. The provider says who somebody is; only the rows here say what they may do.
//!
//! An organization begins with a console key. Once its first owner signed in through a provider,
//! or where the operator registered one, that key and the shared keys of the teams open nothing.

use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use url::Url;

use crate::api::{ApiRequest, ApiResponse};
use crate::auth::{PORTAL_SESSION_TTL_MS, Sealer, issue_credential};
use crate::domain::HostingDomain;
use crate::engine::AWS_SESSION_SECONDS;
use crate::error::{Fault, Result, refuse, refuse_as};
use crate::front::Role;
use crate::js::{insert_some, iso};
use crate::members::{
    Invitation, Member, MemberId, MemberSession, Place, invitation_id, label, member_session_token,
    no_membership,
};
use crate::model::EventStatus;
use crate::participant::issues_aws_access;
use crate::store::{OrganizerPermission, OrganizerPrincipal, OrganizerRole};
use crate::{bail, object};

const SETTING: &str = "identity_provider";
const SECRET: &[u8] = b"TenkaCloud identity provider secret v1";
const INVITATION_PREFIX: &str = "tcin1.";
const HOUR_MS: i64 = 60 * 60 * 1000;
const ORGANIZER_SESSION_MS: i64 = 8 * HOUR_MS;
/// How long a used or outdated invitation stays in the list.
const SHOWN_MS: i64 = 7 * 24 * HOUR_MS;
const MAX_INVITATIONS: i64 = 2_000;

/// How the people of this organization sign in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    /// Whether participants sign in this way too, not only organizers.
    pub participants: bool,
    /// Whether nobody signs in otherwise any more.
    pub in_force: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stored {
    issuer: String,
    client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    participants: bool,
    in_force: bool,
}

/// What an organizer may write down about the provider.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GivenIdentity {
    issuer: String,
    client_id: String,
    /// Absent: what is stored stays.
    client_secret: Option<String>,
    participants: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GivenInvitation {
    role: Option<OrganizerRole>,
    event_id: Option<String>,
    team_ids: Option<Vec<String>>,
    /// How many people may join each team.
    per_team: Option<usize>,
    label: Option<String>,
    hours: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GivenMember {
    role: Option<OrganizerRole>,
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GivenTeam {
    team_id: String,
}

fn given<T: DeserializeOwned>(body: Option<&Value>) -> Result<T> {
    let body = body.unwrap_or(&Value::Null);
    T::deserialize(body).map_err(|error| refuse(400, format!("Invalid request: {error}.")))
}

fn role_name(role: OrganizerRole) -> &'static str {
    role.as_str()
}

/// Who did something, for the history.
fn actor(principal: OrganizerPrincipal) -> String {
    match principal.member() {
        Some(member) => member.to_string(),
        None => "organizer-key".to_owned(),
    }
}

fn identity_required() -> Fault {
    refuse_as(
        403,
        "This organization signs in with its own identity provider. Keys are not accepted.",
        "identity_required",
    )
}

pub fn no_identity() -> Fault {
    refuse_as(
        401,
        "Nobody signs in to an organization of this name here. Check it, or sign in with a key.",
        "identity_not_configured",
    )
}

fn unusable() -> Fault {
    refuse_as(
        401,
        "This invitation is unknown, used, withdrawn or expired. Ask for a new one.",
        "invalid_invitation",
    )
}

/// Whether the service may send browsers and secrets there. The provider itself is asked later.
fn checked_issuer(issuer: &str) -> Result<()> {
    let url = Url::parse(issuer).ok();
    let secure = url.is_some_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    });
    // A provider on the operator's own machine, to rehearse with.
    let rehearsal = issuer.starts_with("http://127.0.0.1:");
    if issuer.len() > 300 || !(secure || rehearsal) {
        bail!(400, "invalid_issuer" => "The issuer is the provider's https address, exactly as the provider writes it.");
    }
    Ok(())
}

impl HostingDomain {
    fn identity_sealer(&self) -> Result<Sealer> {
        Sealer::new(&self.settings.master_key, SECRET)
    }

    /// What is known of the provider without the key of the service.
    fn stored_identity(&self) -> Result<Option<Stored>> {
        if !self.shared() {
            return Ok(None);
        }
        let stored = self.store.setting(SETTING)?;
        Ok(stored.as_deref().map(serde_json::from_str).transpose()?)
    }

    pub fn identity(&self) -> Result<Option<Identity>> {
        let Some(stored) = self.stored_identity()? else {
            return Ok(None);
        };
        let open = |sealed: String| {
            let opened = self.identity_sealer()?.open(&sealed);
            let opened = opened.and_then(|secret| String::from_utf8(secret).ok());
            opened.ok_or_else(|| Fault::internal("The identity provider's secret is unreadable."))
        };
        Ok(Some(Identity {
            client_secret: stored.client_secret.map(open).transpose()?,
            issuer: stored.issuer,
            client_id: stored.client_id,
            participants: stored.participants,
            in_force: stored.in_force,
        }))
    }

    fn store_identity(&self, identity: &Identity) -> Result<()> {
        let secret = identity.client_secret.as_ref();
        let seal = |secret: &String| {
            let sealer = self.identity_sealer()?;
            sealer.seal(&*self.platform, secret.as_bytes())
        };
        let stored = Stored {
            issuer: identity.issuer.clone(),
            client_id: identity.client_id.clone(),
            client_secret: secret.map(seal).transpose()?,
            participants: identity.participants,
            in_force: identity.in_force,
        };
        let stored = serde_json::to_string(&stored)?;
        self.store.put_setting(SETTING, &stored)?;
        if identity.in_force {
            self.store.remove_organizer_key()?;
        }
        Ok(())
    }

    /// Whether the console key and its sessions open nothing.
    pub(crate) fn organizers_need_identity(&self) -> Result<bool> {
        let identity = self.stored_identity()?;
        Ok(self.settings.identity_required || identity.is_some_and(|it| it.in_force))
    }
    /// Whether a team's shared key alone opens nothing.
    pub(crate) fn participants_need_identity(&self) -> Result<bool> {
        let identity = self.stored_identity()?;
        Ok(self.settings.identity_required
            || identity.is_some_and(|identity| identity.in_force && identity.participants))
    }
    pub(crate) fn assert_keys_accepted(&self, door: Role) -> Result<()> {
        let refused = match door {
            Role::Admin => self.organizers_need_identity()?,
            Role::Participant => self.participants_need_identity()?,
        };
        if refused {
            return Err(identity_required());
        }
        Ok(())
    }

    fn checked_identity(&self, identity: &Identity) -> Result<()> {
        checked_issuer(&identity.issuer)?;
        let printable = |value: &str, limit| {
            (1..=limit).contains(&value.len()) && !value.chars().any(char::is_control)
        };
        let secret = identity.client_secret.as_deref();
        if !printable(&identity.client_id, 300) || !secret.is_none_or(|it| printable(it, 1000)) {
            bail!(
                400,
                "The client's id or secret is empty, too long or not printable."
            );
        }
        Ok(())
    }

    /// The operator of the service decides how an organization signs in, from now on. Everybody
    /// who signed in through another provider is a stranger to this one.
    pub fn register_identity(&self, identity: &Identity) -> Result<()> {
        self.checked_identity(identity)?;
        self.store.transaction(|| {
            let until = self.turn_away(&identity.issuer)?;
            self.store_identity(&Identity {
                in_force: true,
                ..identity.clone()
            })?;
            self.audit("operator", "identity.registered", &identity.issuer, until)
        })
    }

    /// Shows out everybody whom another provider than `issuer` vouched for. Says until when a
    /// cloud still lets one of them in.
    fn turn_away(&self, issuer: &str) -> Result<Option<i64>> {
        let known = self.stored_identity()?;
        if known.is_none_or(|known| known.issuer == issuer) {
            return Ok(None);
        }
        let now = self.now();
        let mut until = None;
        for mut member in self.store.members()? {
            until = until.max(member.cloud_access_until.filter(|until| *until > now));
            if member.revoked_at.is_none() {
                member.revoked_at = Some(now);
                self.store.put_member(&member)?;
            }
        }
        self.store.end_all_member_sessions()?;
        Ok(until)
    }

    /// An invitation for the first owner, or for another one where none is left.
    pub fn invite_owner(&self, hours: i64) -> Result<String> {
        if self.identity()?.is_none() {
            bail!(409, "identity_not_configured" => "Register the organization's identity provider first.");
        }
        self.store.transaction(|| {
            let role = Some(OrganizerRole::Admin);
            let (code, _) = self.invite("operator", role, None, None, hours)?;
            Ok(code)
        })
    }

    pub(crate) fn audit(
        &self,
        actor: &str,
        action: &str,
        target: &str,
        cloud_access_until: Option<i64>,
    ) -> Result<()> {
        let mut entry = object!({
            "at": iso(self.now()), "actor": actor, "action": action, "target": target,
        });
        insert_some(&mut entry, "cloudAccessUntil", cloud_access_until.map(iso));
        self.store.record(Value::Object(entry))
    }
    /// Writes down an operation that an organizer completed.
    pub(crate) fn audit_operation(
        &self,
        principal: OrganizerPrincipal,
        request: &ApiRequest,
        response: &ApiResponse,
    ) -> Result<()> {
        let created = response.body.get("eventId").and_then(Value::as_str);
        let action = format!("{} {}", request.method, request.path);
        self.audit(&actor(principal), &action, created.unwrap_or(""), None)
    }

    fn invite(
        &self,
        by: &str,
        role: Option<OrganizerRole>,
        place: Option<Place>,
        label: Option<String>,
        hours: i64,
    ) -> Result<(String, Invitation)> {
        if !(1..=720).contains(&hours) {
            bail!(400, "An invitation is valid for 1 to 720 hours.");
        }
        let credential = issue_credential(&*self.platform, self.settings.tenant.as_deref());
        let code = format!("{INVITATION_PREFIX}{credential}");
        let now = self.now();
        let invitation = Invitation {
            invitation_id: invitation_id(&code),
            label,
            role,
            place,
            invited_by: by.to_owned(),
            created_at: now,
            expires_at: now + hours * HOUR_MS,
            used_by: None,
            revoked_at: None,
        };
        self.store.put_invitation(&invitation)?;
        let target = match (&invitation.place, invitation.role) {
            (Some(place), _) => format!("{}/{}", place.event_id, place.team_id),
            (None, role) => role.map_or("", role_name).to_owned(),
        };
        let target = format!("{} {target}", invitation.invitation_id);
        self.audit(by, "invitation.created", &target, None)?;
        Ok((code, invitation))
    }

    /// The provider to ask at this door, before anybody is known.
    pub fn sign_in_with(&self, door: Role, invitation: Option<&str>) -> Result<Identity> {
        let identity = self.identity()?;
        let identity = identity.filter(|it| door == Role::Admin || it.participants);
        let Some(identity) = identity else {
            // Whether there is such an organization is not for strangers to know.
            return Err(no_identity());
        };
        if let Some(code) = invitation {
            self.usable(door, code)?;
        }
        Ok(identity)
    }

    fn usable(&self, door: Role, code: &str) -> Result<Invitation> {
        let invitation = match code.starts_with(INVITATION_PREFIX) {
            true => self.store.invitation(&invitation_id(code))?,
            false => None,
        };
        let invitation = invitation.filter(|it| it.open(self.now()));
        let invitation = invitation.ok_or_else(unusable)?;
        if invitation.role.is_some() != (door == Role::Admin) {
            bail!(403, "wrong_invitation" => "This invitation is for the other application: organizers and participants sign in at different addresses.");
        }
        Ok(invitation)
    }

    /// Lets in whom `identity` called `subject`. Returns the new session's token and its end.
    pub fn enter(
        &self,
        door: Role,
        identity: &Identity,
        subject: &str,
        invitation: Option<&str>,
    ) -> Result<(String, i64)> {
        self.store.transaction(|| {
            let current = self.sign_in_with(door, None)?;
            if (&current.issuer, &current.client_id) != (&identity.issuer, &identity.client_id) {
                bail!(409, "identity_changed" => "The organization changed its identity provider. Sign in again.");
            }
            let id = self.member_id(&identity.issuer, subject)?;
            let known = self.store.member(id)?;
            let mut member = match invitation {
                Some(code) => self.join(door, id, known, code)?,
                None => known.ok_or_else(no_membership)?,
            };
            self.forget_ended_teams(&mut member)?;
            if !member.may_enter(door) {
                return Err(no_membership());
            }
            let now = self.now();
            member.signed_in_at = now;
            self.store.put_member(&member)?;
            if door == Role::Admin && member.role == Some(OrganizerRole::Admin) && !current.in_force
            {
                // Somebody proved that the provider works and that an owner is left.
                self.store_identity(&Identity {
                    in_force: true,
                    ..current
                })?;
                self.audit(&member.member_id, "identity.in-force", &identity.issuer, None)?;
            }
            let lasts = match door {
                Role::Admin => ORGANIZER_SESSION_MS,
                Role::Participant => PORTAL_SESSION_TTL_MS,
            };
            let invited = invitation.map(|code| self.store.invitation(&invitation_id(code)));
            let invited = invited.transpose()?.flatten().and_then(|it| it.place);
            let team = match (invited, member.teams.as_slice()) {
                _ if door == Role::Admin => None,
                // They came for this one.
                (Some(place), _) => Some(place.team_id),
                (None, [only]) => Some(only.team_id.clone()),
                (None, _) => None,
            };
            let credential = issue_credential(&*self.platform, self.settings.tenant.as_deref());
            let token = member_session_token(&credential);
            let times = (now, now + lasts);
            self.store
                .add_member_session(&token, door, &member, team.as_deref(), times)?;
            Ok((token, now + lasts))
        })
    }

    fn member_id(&self, issuer: &str, subject: &str) -> Result<MemberId> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.settings.master_key.as_bytes())
            .map_err(|error| Fault::internal(error.to_string()))?;
        mac.update(format!("member:{issuer}\n{subject}").as_bytes());
        Ok(MemberId::new(mac.finalize().into_bytes().into()))
    }

    fn join(&self, door: Role, id: MemberId, known: Option<Member>, code: &str) -> Result<Member> {
        let mut invitation = self.usable(door, code)?;
        let now = self.now();
        let mut member = match known {
            // An older invitation does not undo that somebody was shown out.
            Some(member)
                if member
                    .revoked_at
                    .is_some_and(|at| at >= invitation.created_at) =>
            {
                return Err(no_membership());
            }
            Some(member) if member.revoked_at.is_some() => Member {
                revoked_at: None,
                role: None,
                teams: Vec::new(),
                ..member
            },
            Some(member) => member,
            None => Member {
                member_id: id.to_string(),
                label: None,
                role: None,
                teams: Vec::new(),
                created_at: now,
                signed_in_at: now,
                revoked_at: None,
                cloud_access_until: None,
            },
        };
        let joined = match (&invitation.place, invitation.role) {
            (Some(place), None) => {
                if member.plays_for(&place.team_id) {
                    // Whoever it was meant for can still use it.
                    return Ok(member);
                }
                let team = self.store.team(&place.team_id).map_err(|_| unusable())?;
                let event = self.current_event(&team.event_id)?;
                if event.event_id != place.event_id || event.status == EventStatus::Ended {
                    return Err(unusable());
                }
                if member.teams.iter().any(|it| it.event_id == place.event_id) {
                    bail!(409, "already_in_event" => "You already play for another team of this event. Ask the organizers to move you.");
                }
                member.teams.push(place.clone());
                format!("{}/{}", place.event_id, place.team_id)
            }
            (None, Some(role)) => {
                if let Some(present) = member.role {
                    bail!(409, "already_organizer" => "You already organize as {}. An owner can change that.", role_name(present));
                }
                member.role = Some(role);
                role_name(role).to_owned()
            }
            _ => return Err(unusable()),
        };
        if member.label.is_none() {
            member.label.clone_from(&invitation.label);
        }
        invitation.used_by = Some(member.member_id.clone());
        self.store.put_invitation(&invitation)?;
        let target = format!("{} {joined}", invitation.invitation_id);
        self.audit(&member.member_id, "member.joined", &target, None)?;
        Ok(member)
    }

    /// Deleted events leave no teams behind.
    fn forget_ended_teams(&self, member: &mut Member) -> Result<()> {
        let mut kept = Vec::with_capacity(member.teams.len());
        for place in member.teams.drain(..) {
            match self.store.team(&place.team_id) {
                Ok(team) if team.event_id == place.event_id => kept.push(place),
                Err(error) if error.host_error().is_none() => return Err(error),
                _ => {}
            }
        }
        member.teams = kept;
        Ok(())
    }

    /// Ends this session. Whoever holds none is signed out already.
    pub fn leave(&self, token: &str) -> Result<()> {
        self.store.end_member_session(token)
    }

    pub(crate) fn participating_member(&self, token: &str) -> Result<MemberSession> {
        if !self.shared() {
            bail!(
                401,
                "Invalid participant session. Sign in with your team login key."
            );
        }
        self.store
            .member_session(token, Role::Participant, self.now())
    }

    /// What a member asks before they play: which teams there are, and for which one they do.
    pub(crate) fn member_session_route(
        &self,
        request: &ApiRequest,
        session: &MemberSession,
    ) -> Result<Option<ApiResponse>> {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/portal/session") => {}
            ("POST", "/portal/session/team") => {
                let GivenTeam { team_id } = given(request.body.as_ref())?;
                if !session.member.plays_for(&team_id) {
                    return Err(no_membership());
                }
                self.store.choose_team(&request.token, &team_id)?;
                return Ok(Some(ApiResponse::ok(json!({ "teamId": team_id }))));
            }
            _ => return Ok(None),
        }
        let mut teams = Vec::new();
        for place in &session.member.teams {
            let Ok(team) = self.store.team(&place.team_id) else {
                continue;
            };
            let event = self.current_event(&team.event_id)?;
            teams.push(json!({
                "eventId": event.event_id, "eventName": event.name, "eventStatus": event.status,
                "teamId": team.team_id, "teamName": team.display_name,
            }));
        }
        let mut body = object!({
            "memberId": session.id.to_string(), "expiresAt": session.expires, "teams": teams,
        });
        insert_some(&mut body, "teamId", session.team_id.clone());
        Ok(Some(ApiResponse::ok(Value::Object(body))))
    }

    /// Writes down what a member did for their team, and until when a cloud lets them in.
    pub(crate) fn audit_member(
        &self,
        id: MemberId,
        request: &ApiRequest,
        team_id: &str,
    ) -> Result<()> {
        if let Some(environment) = issues_aws_access(request) {
            let until = self.now() + i64::from(AWS_SESSION_SECONDS) * 1000;
            if let Some(mut member) = self.store.member(id)? {
                member.cloud_access_until = member.cloud_access_until.max(Some(until));
                self.store.put_member(&member)?;
            }
            let target = format!("{team_id} {environment}");
            return self.audit(&id.to_string(), "cloud-access.issued", &target, Some(until));
        }
        // A Battle keeps its own record of every move.
        if request.method == "GET" || request.path.starts_with("/portal/me/coordination/") {
            return Ok(());
        }
        let action = format!("{} {}", request.method, request.path);
        self.audit(&id.to_string(), &action, team_id, None)
    }

    fn identity_view(&self) -> Result<Value> {
        Ok(match self.identity()? {
            None => json!({ "configured": false }),
            Some(identity) => json!({
                "configured": true,
                "issuer": identity.issuer,
                "clientId": identity.client_id,
                "hasClientSecret": identity.client_secret.is_some(),
                "participants": identity.participants,
                "inForce": identity.in_force,
            }),
        })
    }

    fn put_identity(&self, principal: OrganizerPrincipal, body: Option<&Value>) -> Result<Value> {
        let given: GivenIdentity = given(body)?;
        let known = self.identity()?;
        let same = known.as_ref().is_some_and(|known| {
            (&known.issuer, &known.client_id) == (&given.issuer, &given.client_id)
        });
        let in_force = known.as_ref().is_some_and(|known| known.in_force);
        if in_force && !same {
            // Everybody here would be a stranger to another provider, the owner included.
            bail!(409, "identity_in_force" => "This provider is in use. Ask the operator of the service to change it.");
        }
        let kept = known.filter(|_| same);
        let identity = Identity {
            issuer: given.issuer,
            client_id: given.client_id,
            client_secret: match given.client_secret {
                Some(secret) => Some(secret).filter(|secret| !secret.is_empty()),
                None => kept.as_ref().and_then(|kept| kept.client_secret.clone()),
            },
            participants: given
                .participants
                .unwrap_or(kept.is_none_or(|kept| kept.participants)),
            in_force,
        };
        self.checked_identity(&identity)?;
        let until = self.turn_away(&identity.issuer)?;
        self.store_identity(&identity)?;
        self.audit(
            &actor(principal),
            "identity.changed",
            &identity.issuer,
            until,
        )?;
        self.identity_view()
    }

    fn invitation_view(&self, invitation: &Invitation) -> Value {
        let mut view = object!({
            "invitationId": invitation.invitation_id,
            "invitedBy": invitation.invited_by,
            "createdAt": iso(invitation.created_at),
            "expiresAt": iso(invitation.expires_at),
            "status": if invitation.used_by.is_some() {
                "used"
            } else if invitation.revoked_at.is_some() {
                "revoked"
            } else if invitation.open(self.now()) {
                "open"
            } else {
                "expired"
            },
        });
        insert_some(&mut view, "label", invitation.label.clone());
        insert_some(&mut view, "role", invitation.role.map(role_name));
        if let Some(place) = &invitation.place {
            view.extend(self.place_view(place));
        }
        insert_some(&mut view, "usedBy", invitation.used_by.clone());
        Value::Object(view)
    }
    fn place_view(&self, place: &Place) -> Map<String, Value> {
        let mut view = object!({ "eventId": place.event_id, "teamId": place.team_id });
        let team = self.store.team(&place.team_id).ok();
        insert_some(&mut view, "teamName", team.map(|team| team.display_name));
        view
    }

    fn invite_people(
        &self,
        principal: OrganizerPrincipal,
        body: Option<&Value>,
    ) -> Result<ApiResponse> {
        let given: GivenInvitation = given(body)?;
        if self.identity()?.is_none() {
            bail!(409, "identity_not_configured" => "Register the organization's identity provider first.");
        }
        let label = label(given.label)?;
        let hours = given.hours.unwrap_or(72);
        let mut places = Vec::new();
        match (given.role, &given.event_id) {
            (Some(_), None) if given.team_ids.is_none() && given.per_team.is_none() => {
                principal.require(OrganizerPermission::ManageMembers)?;
                places.push(None);
            }
            (None, Some(event_id)) => {
                let identity = self.identity()?;
                if !identity.is_some_and(|identity| identity.participants) {
                    bail!(409, "identity_not_configured" => "Participants of this organization sign in with their team's key.");
                }
                let event = self.current_event(event_id)?;
                let teams = self.store.teams(&event.event_id)?;
                let mut wanted = given.team_ids;
                let chosen = |team_id: &String| match &mut wanted {
                    None => true,
                    Some(wanted) => {
                        let before = wanted.len();
                        wanted.retain(|id| id != team_id);
                        wanted.len() < before
                    }
                };
                let mut ids: Vec<String> = teams.into_iter().map(|team| team.team_id).collect();
                ids.retain(chosen);
                if ids.is_empty() || wanted.is_some_and(|wanted| !wanted.is_empty()) {
                    bail!(404, "Team not found in this event.");
                }
                let each = given.per_team.unwrap_or(1);
                if !(1..=50).contains(&each) {
                    bail!(400, "Invite 1 to 50 people for each team at once.");
                }
                for team_id in ids {
                    let place = Place {
                        event_id: event.event_id.clone(),
                        team_id,
                    };
                    places.extend(std::iter::repeat_n(Some(place), each));
                }
            }
            _ => bail!(
                400,
                "Invite either an organizer with a role, or participants of an event."
            ),
        }
        let now = self.now();
        for invitation in self.store.invitations()? {
            let ended = invitation.revoked_at.unwrap_or(invitation.expires_at);
            if now - ended >= SHOWN_MS {
                self.store.delete_invitation(&invitation.invitation_id)?;
            }
        }
        let known = usize::try_from(self.store.count("host_invitations")?).unwrap_or(usize::MAX);
        if known.saturating_add(places.len()) > MAX_INVITATIONS as usize {
            bail!(409, "too_many_invitations" => "Withdraw invitations that nobody needs first.");
        }
        let by = actor(principal);
        let mut items = Vec::with_capacity(places.len());
        let several = places.len() > 1;
        for (index, place) in places.into_iter().enumerate() {
            // Tells people apart whom one request invites.
            let label = label.as_ref().map(|label| match several {
                true => format!("{label} {}", index + 1),
                false => label.clone(),
            });
            let (code, invitation) = self.invite(&by, given.role, place, label, hours)?;
            let mut view = self.invitation_view(&invitation);
            // Shown now and never again.
            view["code"] = code.into();
            items.push(view);
        }
        Ok(ApiResponse::new(201, json!({ "items": items })))
    }

    fn member_view(&self, member: &Member) -> Value {
        let teams = member.teams.iter().map(|place| self.place_view(place));
        let teams: Vec<Value> = teams.map(Value::Object).collect();
        let mut view = object!({
            "memberId": member.member_id,
            "enabled": member.revoked_at.is_none(),
            "teams": teams,
            "createdAt": iso(member.created_at),
            "signedInAt": iso(member.signed_in_at),
        });
        insert_some(&mut view, "label", member.label.clone());
        insert_some(&mut view, "role", member.role.map(role_name));
        insert_some(&mut view, "revokedAt", member.revoked_at.map(iso));
        insert_some(
            &mut view,
            "cloudAccessUntil",
            member.cloud_access_until.map(iso),
        );
        Value::Object(view)
    }

    fn known_member(&self, id: &str) -> Result<(MemberId, Member)> {
        let id = MemberId::parse(id);
        let member = id.map(|id| self.store.member(id)).transpose()?.flatten();
        match (id, member) {
            (Some(id), Some(member)) => Ok((id, member)),
            _ => Err(refuse(404, "Member not found.")),
        }
    }
    /// An organization always has an owner who can sign in.
    fn assert_another_owner(&self, member: &Member) -> Result<()> {
        let owns = |member: &Member| {
            member.revoked_at.is_none() && member.role == Some(OrganizerRole::Admin)
        };
        if !owns(member) {
            return Ok(());
        }
        let members = self.store.members()?;
        let others = members.iter().filter(|it| it.member_id != member.member_id);
        if others.filter(|other| owns(other)).count() == 0 {
            bail!(409, "last_owner" => "Invite another owner first: the organization would be left without one.");
        }
        Ok(())
    }

    /// Organizers show out each other; whoever runs events shows out participants only.
    fn assert_may_show_out(&self, principal: OrganizerPrincipal, member: &Member) -> Result<()> {
        principal.require(match member.role {
            Some(_) => OrganizerPermission::ManageMembers,
            None => OrganizerPermission::RevealTeamKeys,
        })
    }

    fn change_member(
        &self,
        principal: OrganizerPrincipal,
        id: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        principal.require(OrganizerPermission::ManageMembers)?;
        let given: GivenMember = given(body)?;
        let (_, mut member) = self.known_member(id)?;
        if member.revoked_at.is_some() {
            bail!(409, "This person was shown out. Invite them again.");
        }
        if let Some(role) = given.role {
            if member.role.is_none() {
                bail!(
                    409,
                    "This person does not organize. Invite them as an organizer."
                );
            }
            if role != OrganizerRole::Admin {
                self.assert_another_owner(&member)?;
            }
            member.role = Some(role);
            let target = format!("{id} {}", role_name(role));
            self.audit(&actor(principal), "member.role-changed", &target, None)?;
        }
        if given.label.is_some() {
            member.label = label(given.label)?;
        }
        self.store.put_member(&member)?;
        Ok(self.member_view(&member))
    }

    /// Refuses this one person from their next request on. What a cloud already issued to them
    /// ends by itself, and the answer and the history say when.
    fn show_out(&self, principal: OrganizerPrincipal, id: &str) -> Result<Value> {
        let (member_id, mut member) = self.known_member(id)?;
        self.assert_may_show_out(principal, &member)?;
        self.assert_another_owner(&member)?;
        let now = self.now();
        member.revoked_at.get_or_insert(now);
        self.store.end_member_sessions(member_id)?;
        self.store.put_member(&member)?;
        let until = member.cloud_access_until.filter(|until| *until > now);
        self.audit(&actor(principal), "member.revoked", id, until)?;
        Ok(self.member_view(&member))
    }

    fn leave_team(&self, principal: OrganizerPrincipal, id: &str, team_id: &str) -> Result<Value> {
        principal.require(OrganizerPermission::RevealTeamKeys)?;
        let (_, mut member) = self.known_member(id)?;
        if !member.plays_for(team_id) {
            bail!(404, "This person does not play for that team.");
        }
        member.teams.retain(|place| place.team_id != team_id);
        self.store.put_member(&member)?;
        let until = member
            .cloud_access_until
            .filter(|until| *until > self.now());
        let target = format!("{id} {team_id}");
        self.audit(&actor(principal), "member.left-team", &target, until)?;
        Ok(self.member_view(&member))
    }

    fn withdraw(&self, principal: OrganizerPrincipal, id: &str) -> Result<Value> {
        let invitation = self.store.invitation(id)?;
        let Some(mut invitation) = invitation else {
            bail!(404, "Invitation not found.");
        };
        principal.require(match invitation.role {
            Some(_) => OrganizerPermission::ManageMembers,
            None => OrganizerPermission::RevealTeamKeys,
        })?;
        if invitation.used_by.is_some() {
            bail!(
                409,
                "This invitation was used. Show the person out instead."
            );
        }
        if invitation.revoked_at.is_none() {
            invitation.revoked_at = Some(self.now());
            self.store.put_invitation(&invitation)?;
            self.audit(&actor(principal), "invitation.revoked", id, None)?;
        }
        Ok(self.invitation_view(&invitation))
    }

    /// Who belongs to the organization. Only a shared service has members.
    pub(crate) fn member_route(
        &self,
        request: &ApiRequest,
        principal: OrganizerPrincipal,
    ) -> Result<Option<ApiResponse>> {
        use OrganizerPermission::{ManageMembers, RevealTeamKeys};
        if !self.shared() {
            return Ok(None);
        }
        let parts = request.path.split('/').filter(|part| !part.is_empty());
        let parts: Vec<&str> = parts.collect();
        let body = request.body.as_ref();
        let answer = |body| Ok(Some(ApiResponse::ok(body)));
        match (request.method.as_str(), parts.as_slice()) {
            ("GET", ["identity-provider"]) => {
                principal.require(ManageMembers)?;
                answer(self.identity_view()?)
            }
            ("PUT", ["identity-provider"]) => {
                principal.require(ManageMembers)?;
                let changed = || self.put_identity(principal, body);
                answer(self.store.transaction(changed)?)
            }
            ("GET", ["members"]) => {
                principal.require(RevealTeamKeys)?;
                let members = self.store.members()?;
                let items: Vec<Value> = members.iter().map(|it| self.member_view(it)).collect();
                answer(json!({ "items": items }))
            }
            ("PATCH", ["members", id]) => {
                let changed = || self.change_member(principal, id, body);
                answer(self.store.transaction(changed)?)
            }
            ("DELETE", ["members", id]) => {
                let changed = || self.show_out(principal, id);
                answer(self.store.transaction(changed)?)
            }
            ("DELETE", ["members", id, "teams", team_id]) => {
                let changed = || self.leave_team(principal, id, team_id);
                answer(self.store.transaction(changed)?)
            }
            ("GET", ["invitations"]) => {
                principal.require(RevealTeamKeys)?;
                let invitations = self.store.invitations()?;
                let items = invitations.iter().map(|it| self.invitation_view(it));
                answer(json!({ "items": items.collect::<Vec<Value>>() }))
            }
            ("POST", ["invitations"]) => {
                principal.require(RevealTeamKeys)?;
                let invited = || self.invite_people(principal, body);
                self.store.transaction(invited).map(Some)
            }
            ("DELETE", ["invitations", id]) => {
                let changed = || self.withdraw(principal, id);
                answer(self.store.transaction(changed)?)
            }
            ("GET", ["history"]) => {
                principal.require(ManageMembers)?;
                let before = request.query.get("before").map(str::parse::<i64>);
                let Ok(before) = before.transpose() else {
                    bail!(400, "Invalid page.");
                };
                let (items, earlier) = self.store.recorded(before)?;
                let mut body = object!({ "items": items });
                insert_some(&mut body, "before", earlier);
                answer(Value::Object(body))
            }
            _ => Ok(None),
        }
    }
}
