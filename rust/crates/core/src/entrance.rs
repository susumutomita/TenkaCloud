//! Event admission. A seat is an event-local person, never a team credential.
//! Only the door is shared. Once inside, each request looks up the current assignment.
use crate::{
    api::{ApiRequest, ApiResponse},
    auth::PortalSession,
    bail,
    domain::HostingDomain,
    error::{Result, refuse},
    js::sha256_hex,
    model::{EventStatus, HostedEvent, Team, object, text},
    params,
    platform::{identifier, random_below},
    rules::membership::{self, Assignment, Entry},
    store::HostStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone)]
struct Pass {
    link: String,
    code: String,
    expires: i64,
}
#[derive(Serialize, Deserialize)]
struct Person {
    id: String,
    name: String,
    team: Option<String>,
    waiting: Option<String>,
    transfer: Option<Pass>,
    client: String,
    member: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Room {
    event: String,
    mode: String,
    open: bool,
    door: Pass,
    roster: BTreeMap<String, String>,
    people: Vec<Person>,
    count: usize,
}
fn key(id: &str) -> String {
    format!("entrance:{id}")
}
fn started(event: &HostedEvent, now: i64) -> bool {
    event.starts().is_some_and(|at| at <= now)
}
fn ended(event: &HostedEvent, now: i64) -> bool {
    crate::model::scoring_ended(event) || event.ends().is_some_and(|at| at <= now)
}
impl HostStore {
    fn read_room(&self, encoded: &str) -> Result<Room> {
        if let Some(keys) = &self.entrance_keys {
            let bytes = keys
                .open(encoded)
                .ok_or_else(|| crate::error::Fault::internal("Could not open entrance data."))?;
            return Ok(serde_json::from_slice(&bytes)?);
        }
        Ok(serde_json::from_str(encoded)?)
    }
    pub(crate) fn has_entrance(&self, event: &str) -> Result<bool> {
        Ok(self.setting(&key(event))?.is_some())
    }
    fn room(&self, event: &str) -> Result<Option<Room>> {
        let room = self
            .setting(&key(event))?
            .map(|s| self.read_room(&s))
            .transpose()?;
        if room.as_ref().is_some_and(|r| r.event != event) {
            bail!(409, "Unexpected event.");
        }
        Ok(room)
    }
    fn rooms(&self) -> Result<Vec<Room>> {
        self.database
            .query(
                "SELECT value FROM host_settings WHERE key GLOB 'entrance:*'",
                &[],
            )?
            .iter()
            .map(|row| self.read_room(crate::db::text(row, 0)?))
            .collect()
    }
    fn save_room(&self, room: &Room) -> Result<()> {
        let mut encoded = serde_json::to_string(room)?;
        if let Some(keys) = &self.entrance_keys {
            encoded = keys.seal_alike(encoded.as_bytes())?;
        }
        self.put_setting(&key(&room.event), &encoded)
    }
    pub(crate) fn clear_room(&self, id: &str) -> Result<()> {
        if self.refers() && self.room(id)?.is_some() {
            for mut member in self.members()? {
                if member.entrances.iter().any(|event| event == id) {
                    member.entrances.retain(|event| event != id);
                    self.put_member(&member)?;
                }
            }
        }
        self.run("DELETE FROM host_settings WHERE key=?", params![key(id)])
    }
    pub(crate) fn competing(&self, id: &str) -> Result<Vec<Team>> {
        Ok(self.teams(id)?.into_iter().filter(|t| !absent(t)).collect())
    }
}
pub(crate) fn absent(team: &Team) -> bool {
    team.extra.get("absent") == Some(&Value::Bool(true))
}
fn names(teams: &[Team]) -> Vec<&str> {
    teams.iter().map(|t| t.team_id.as_str()).collect()
}
impl Person {
    fn place(&mut self, teams: &[&str], live: bool, entry: Entry<'_>) -> Result<()> {
        (self.team, self.waiting) = match membership::assign(teams, live, entry)? {
            Assignment::Team(id) => (Some(id.to_owned()), None),
            Assignment::Waiting(reason) => (None, Some(reason.to_owned())),
        };
        Ok(())
    }
}
impl Room {
    fn team_list(&self, teams: &[Team]) -> Value {
        Value::Array(
            teams
                .iter()
                .take(self.count)
                .filter(|t| !absent(t))
                .map(|t| {
                    json!({"id":t.team_id,"name":t.display_name,
   "count":self.people.iter().filter(|p|p.team.as_ref()==Some(&t.team_id)).count()})
                })
                .collect(),
        )
    }
    fn view(
        &self,
        event: &HostedEvent,
        teams: &[Team],
        now: i64,
        person: Option<&Person>,
    ) -> Value {
        let live = started(event, now);
        let mut view =
            json!({"event":event.name,"mode":self.mode,"live":live,"ended":ended(event,now)});
        if let Some(me) = person {
            let choose = membership::may_choose(&self.mode, live, ended(event, now));
            view["choose"] = json!(choose);
            if choose {
                view["teams"] = self.team_list(teams);
            }
            view["name"] = json!(me.name);
            view["waiting"] = json!(me.waiting);
            if let Some(team) = teams.iter().find(|t| Some(&t.team_id) == me.team.as_ref()) {
                view["team"] = json!(team.display_name);
                view["selected"] = json!(team.team_id);
                view["peers"] = json!(
                    self.people
                        .iter()
                        .filter(|p| p.id != me.id && p.team == me.team)
                        .map(|p| &p.name)
                        .collect::<Vec<_>>()
                );
            }
        } else {
            view["teams"] = self.team_list(teams);
            view["people"] = json!(
                self.people
                    .iter()
                    .map(|p| json!({"id":p.id,"name":p.name,"team":p.team,"waiting":p.waiting}))
                    .collect::<Vec<_>>()
            );
            view["canDraw"] = json!(membership::may_draw(&self.mode, live, ended(event, now)));
            view["open"] = json!(self.open);
            view["capacity"] = json!(teams.len());
            view["ready"] = json!(event.status == EventStatus::Ready);
            view["shared"] = json!(
                event
                    .problems
                    .iter()
                    .any(|p| p.runtime == Some(crate::model::Runtime::Coordination))
            );
            view["reservedEnd"] = json!(
                event
                    .ends_at
                    .clone()
                    .or_else(|| event.held_start.as_ref()?.end_from(Some(now)))
            );
            view["prepare"] = json!(event.status == EventStatus::Draft);
            if self.open {
                view["link"] = json!(self.door.link);
                view["code"] = json!(self.door.code);
            }
        }
        view
    }
    fn add(&mut self, person: &mut Person, teams: &[Team], live: bool) -> Result<()> {
        let entry = match self.mode.as_str() {
            "roster" => Entry::Roster(
                self.roster.get(&person.name).map(String::as_str),
                self.people.iter().any(|p| p.name == person.name),
            ),
            "draw" => Entry::Draw(None),
            _ => Entry::Choose(None),
        };
        person.place(&names(teams), live, entry)
    }
}

impl HostingDomain {
    pub(crate) fn room_for_identity(&self, invitation: &str) -> Result<Option<String>> {
        let Some(link) = invitation.strip_prefix("tcin1.") else {
            return Ok(None);
        };
        for room in self.store.rooms()? {
            if ((room.open && room.door.link == link)
                || room.people.iter().any(|p| {
                    p.transfer
                        .as_ref()
                        .is_some_and(|pass| pass.link == link && pass.expires > self.now())
                }))
                && !ended(&self.store.event(&room.event)?, self.now())
            {
                return Ok(Some(room.event));
            }
        }
        Ok(None)
    }
    fn pass(&self, personal: bool) -> Result<Pass> {
        let now = self.now();
        let mut taken = Vec::new();
        for room in self.store.rooms()? {
            if room.open {
                taken.push(room.door.code);
            }
            taken.extend(
                room.people
                    .into_iter()
                    .filter_map(|p| p.transfer)
                    .filter(|x| x.expires > now)
                    .map(|x| x.code),
            );
        }
        // Bound the number of simultaneous short secrets for this service.
        if taken.len() >= 2000 {
            bail!(429, "Wait for another transfer to finish.");
        }
        let alphabet = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
        for _ in 0..16 {
            let code: String = (0..8)
                .map(|_| {
                    alphabet[random_below(&*self.platform, alphabet.len() as u32) as usize] as char
                })
                .collect();
            if !taken.contains(&code) {
                return Ok(Pass {
                    code,
                    link: self.issue_credential(),
                    expires: if personal { now + 600_000 } else { i64::MAX },
                });
            }
        }
        bail!(503, "Could not issue a unique code.")
    }
    fn transfer(&self, p: &mut Person) -> Result<Value> {
        let pass = self.pass(true)?;
        let result = json!({"link":pass.link,"code":pass.code,"expiresAt":pass.expires,"organization":self.settings.tenant.as_deref()});
        p.transfer = Some(pass);
        Ok(result)
    }
    pub(crate) fn room_admin(
        &self,
        event: &mut HostedEvent,
        request: &ApiRequest,
    ) -> Result<ApiResponse> {
        self.store.transaction(|| {
            let id = event.event_id.clone();
            let now = self.now();
            let live = started(event, now);
            let mut teams = self.store.teams(&id)?;
            let current = self.store.room(&id)?;
            let new = current.is_none();
            let aws = teams.iter().any(|t| t.aws.is_some());

            if teams.len() < 2 || ended(event, now) || self.settings.practice.is_some() {
                bail!(409, "This event has no shared entrance.");
            }
            if request.method == "GET" && new {
                return Ok(ApiResponse::ok(json!({"aws":aws})));
            }
            let write = request.method == "POST";
            if !write && request.method != "GET" {
                bail!(405, "Unsupported method.");
            }
            let body = request.body.as_ref().unwrap_or(&Value::Null);
            let action = if write {
                body["action"].as_str().unwrap_or("")
            } else {
                "read"
            };
            if current.is_none() && action != "open" {
                bail!(409, "Open the entrance first.");
            }
            let mut room = match current {
                Some(r) => r,
                None => Room {
                    event: id.clone(),
                    mode: "choose".into(),
                    door: self.pass(false)?,
                    open: false,
                    roster: BTreeMap::new(),
                    people: vec![],
                    count: teams.len(),
                },
            };
            let mut transfer = None;
            match action {
                "read" => {}
                "open" if !live && room.people.is_empty() && new && event.starts_at.is_none() => {
                    let mode = text(body.get("mode"), "mode", 10)?;
                    if !matches!(mode.as_str(), "choose" | "roster" | "draw") {
                        bail!(400, "Choose how people join.");
                    }
                    room.mode = mode;
                    room.roster.clear();
                    if room.mode == "roster" {
                        let raw = body["roster"]
                            .as_str()
                            .filter(|s| s.len() <= 50000)
                            .ok_or_else(|| refuse(422, "Paste two columns."))?;
                        let mut groups = Vec::<String>::new();
                        let mut rows = BTreeMap::new();
                        for row in raw.lines().filter(|l| !l.trim().is_empty()) {
                            let Some((name, team)) = row.split_once(['\t', ',', '、']) else {
                                bail!(422, "Paste two columns: name and team.");
                            };
                            let (name, team) = (name.trim(), team.trim());
                            if name.is_empty()
                                || team.is_empty()
                                || name.chars().count() > 50
                                || team.chars().count() > 50
                                || team.contains(['\t', ',', '、'])
                            {
                                bail!(422, "Check the roster columns.");
                            }
                            if !groups.iter().any(|g| g == team) {
                                groups.push(team.to_owned());
                            }
                            let index = groups.iter().position(|g| g == team).expect("inserted");
                            if rows.insert(name.to_owned(), index).is_some() {
                                bail!(422, "Use a distinct name for each person.");
                            }
                        }
                        if groups.is_empty() {
                            bail!(422, "Paste the roster.");
                        }
                        self.ensure_seats(event, &mut teams, groups.len(), body)?;
                        room.roster = rows
                            .into_iter()
                            .map(|(name, i)| (name, teams[i].team_id.clone()))
                            .collect();
                        for (t, label) in teams.iter_mut().zip(groups) {
                            t.display_name = label;
                            self.store.put_team(t)?;
                        }
                    }
                    room.count = teams.len();
                    room.open = true;
                }
                "close" => room.open = false,
                "replace" => {
                    room.open = true;
                    room.door = self.pass(false)?;
                }
                "draw" if membership::may_draw(&room.mode, live, ended(event, now)) => {
                    let count = membership::group_count(
                        room.people.len(),
                        body["size"].as_u64().map(|n| n as usize),
                        body["count"].as_u64().unwrap_or(teams.len() as u64) as usize,
                    )?;
                    self.ensure_seats(event, &mut teams, count, body)?;
                    room.count = count;
                    let ids = names(&teams[..count]);
                    let mut order: Vec<_> = (0..room.people.len()).collect();
                    for i in (1..order.len()).rev() {
                        order.swap(i, random_below(&*self.platform, (i + 1) as u32) as usize);
                    }
                    for (pos, index) in order.into_iter().enumerate() {
                        room.people[index].place(&ids, false, Entry::Draw(Some(pos)))?;
                    }
                }
                "move" | "remove" | "transfer" => {
                    let who = text(body.get("person"), "person", 40)?;
                    let index = room
                        .people
                        .iter()
                        .position(|p| p.id == who)
                        .ok_or_else(|| refuse(404, "Person not found."))?;
                    if action == "remove" {
                        room.people.remove(index);
                    } else if action == "transfer" {
                        transfer = Some(self.transfer(&mut room.people[index])?);
                    } else {
                        let target = text(body.get("team"), "team", 40)?;
                        let ids = names(&teams[..room.count]);
                        if teams.iter().any(|t| t.team_id == target && absent(t)) {
                            bail!(409, "Choose a competing team.");
                        }
                        room.people[index].place(&ids, live, Entry::Host(&target))?;
                    }
                }
                "start" if !live => {
                    let assigned = room
                        .people
                        .iter()
                        .filter_map(|p| p.team.as_deref())
                        .collect::<Vec<_>>();
                    let excluded = membership::absent_teams(
                        &names(&teams),
                        &assigned,
                        body["confirmEmpty"] == true,
                    )?
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                    for t in &mut teams {
                        if excluded.contains(&t.team_id) {
                            t.extra.insert("absent".into(), json!(true));
                            self.store.put_team(t)?;
                        }
                    }
                    let mut schedule = json!({"startNow":true});
                    if let Some(minutes) = body.get("durationMinutes") {
                        schedule["durationMinutes"] = minutes.clone();
                    }
                    self.apply_schedule(event, object(Some(&schedule))?)?;
                }
                _ => bail!(409, "This action is unavailable now."),
            }
            if matches!(action, "open" | "replace") && !room.door.link.ends_with(&id) {
                room.door.link.push_str(&id);
            }
            if write {
                self.store.save_room(&room)?;
            }
            let mut result = room.view(event, &teams, now, None);
            if !write && request.query.get("present") == Some("true") {
                result["total"] = json!(room.people.len());
                result["people"] = json!(
                    room.people
                        .iter()
                        .filter(|p| room.mode == "draw" && p.team.is_some())
                        .map(|p| json!({"name":p.name,"team":p.team}))
                        .collect::<Vec<_>>()
                );
                if room.mode != "draw" {
                    result["teams"] = json!([]);
                }
            }
            result["aws"] = json!(aws);
            result["organization"] = json!(self.settings.tenant.as_deref());
            result["transfer"] = json!(transfer);
            Ok(ApiResponse::ok(result))
        })
    }
}

impl HostingDomain {
    fn ensure_seats(
        &self,
        event: &mut HostedEvent,
        teams: &mut Vec<Team>,
        count: usize,
        body: &Value,
    ) -> Result<()> {
        if count <= teams.len() {
            return Ok(());
        }
        self.assert_idle(&event.event_id)?;
        if event.starts_at.is_some() || count > 40 || count * event.problems.len() > 40 {
            bail!(422, "Check the team and problem limits before scheduling.");
        }
        crate::coordination::assert_roster(&event.problems, count)?;
        self.assert_instances(&event.problems, count)?;
        let needs = teams.iter().any(|t| t.aws.is_some());
        let mut accounts = self
            .store
            .accounts()?
            .into_iter()
            .filter(|a| {
                a.verified
                    && !a.hosting_account
                    && self
                        .settings
                        .account_connection
                        .as_ref()
                        .is_some_and(|host| {
                            match (host.selects_authority(), &a.simulator_authority) {
                                (true, Some(binding)) => host
                                    .select_authority(binding)
                                    .is_ok_and(|selected| selected.region() == a.region),
                                (false, None) => host.region() == a.region,
                                _ => false,
                            }
                        })
                    && !teams.iter().any(|t| {
                        t.aws.as_ref().is_some_and(|target| {
                            target.account_id == a.aws_account_id
                                && target.simulator_authority == a.simulator_authority
                        })
                    })
            })
            .collect::<Vec<_>>();
        if needs && accounts.len() < count - teams.len() {
            let missing = count - teams.len() - accounts.len();
            bail!(422,"accounts_needed" => "Connect {missing} more AWS account(s).");
        }
        if needs && body["confirmAccounts"] != true {
            bail!(409,"confirm_accounts" => "Confirm the additional AWS accounts before preparing more teams.");
        }
        let mut rows = vec![];
        for i in teams.len()..count {
            let mut row = json!({"internalSlug":format!("group-{}",i+1)});
            if needs {
                let account = accounts.pop().expect("checked count");
                row["awsAccountId"] = json!(account.aws_account_id);
                if let Some(binding) = account.simulator_authority {
                    row["simulatorAuthority"] = json!(binding);
                }
            }
            rows.push(row);
        }
        for t in self.create_teams(event, &rows)? {
            if teams
                .iter()
                .any(|other| other.internal_slug == t.internal_slug)
            {
                bail!(422, "Team slug is already in use.");
            }
            self.store.put_team(&t)?;
            teams.push(t);
        }
        event.status = EventStatus::Draft;
        self.save_event(event)
    }

    fn seat(&self, token: &str) -> Result<(Room, usize)> {
        self.identify_person(token, "seat_")
    }
    fn identify_person(&self, token: &str, purpose: &str) -> Result<(Room, usize)> {
        let invalid = || refuse(401, "Sign in again.");
        let PortalSession::Active { login_key } = self.portal_sessions.open(token, self.now())
        else {
            return Err(invalid());
        };
        let (id, person) = login_key
            .strip_prefix(purpose)
            .and_then(|s| s.split_at_checked(26))
            .ok_or_else(invalid)?;
        let room = self.store.room(id)?.ok_or_else(invalid)?;
        let index = room
            .people
            .iter()
            .position(|p| p.id == person)
            .ok_or_else(invalid)?;
        if let Some(member) = &room.people[index].member {
            let member = crate::members::MemberId::parse(member).ok_or_else(invalid)?;
            if self
                .store
                .member(member)?
                .is_none_or(|m| m.revoked_at.is_some() || !m.entrances.contains(&room.event))
            {
                return Err(invalid());
            }
        } else {
            self.assert_keys_accepted(crate::front::Role::Participant)?;
        }
        Ok((room, index))
    }

    pub(crate) fn seat_team(
        &self,
        token: &str,
    ) -> Result<(Team, Option<crate::members::MemberId>)> {
        let (room, index) = self.seat(token)?;
        let id = room.people[index]
            .team
            .as_deref()
            .ok_or_else(|| refuse(409, "Wait for a team."))?;
        let team = self.store.team(id)?;
        if team.event_id != room.event || absent(&team) {
            bail!(403, "This team is unavailable.");
        }
        let member = room.people[index]
            .member
            .as_deref()
            .map(|id| {
                crate::members::MemberId::parse(id).ok_or_else(|| refuse(401, "Sign in again."))
            })
            .transpose()?;
        Ok((team, member))
    }

    pub(crate) fn person_action(&self, request: &ApiRequest) -> Result<ApiResponse> {
        if request.method == "POST"
            && request
                .body
                .as_ref()
                .is_some_and(|body| body["action"] == "resume")
        {
            let (room, index) = self.identify_person(&request.token, "back_")?;
            let event = self.store.event(&room.event)?;
            if ended(&event, self.now()) {
                bail!(410, "The event is over.");
            }
            return self.personal_session(&event, &room.people[index].id);
        }
        let (mut room, index) = self.seat(&request.token)?;
        let event = self.store.event(&room.event)?;
        let now = self.now();
        let teams = self.store.teams(&room.event)?;
        let mut transfer = None;
        if request.method == "POST" {
            if ended(&event, now) {
                bail!(410, "The event is over.");
            }
            let body = object(request.body.as_ref())?;
            match body.get("action").and_then(Value::as_str) {
                Some("choose")
                    if membership::may_choose(
                        &room.mode,
                        started(&event, now),
                        ended(&event, now),
                    ) =>
                {
                    let team = text(body.get("team"), "team", 40)?;
                    room.people[index].place(
                        &names(&teams),
                        started(&event, now),
                        Entry::Choose(Some(&team)),
                    )?;
                }
                Some("transfer") => transfer = Some(self.transfer(&mut room.people[index])?),
                _ => bail!(403, "Only the organizer can do that."),
            }
            self.store.save_room(&room)?;
        } else if request.method != "GET" {
            bail!(405, "Unsupported method.");
        }
        let mut view = room.view(&event, &teams, now, Some(&room.people[index]));
        view["transfer"] = json!(transfer);
        Ok(ApiResponse::ok(view))
    }

    fn personal_session(&self, event: &HostedEvent, id: &str) -> Result<ApiResponse> {
        let seat = format!("seat_{}{id}", event.event_id);
        let (token, expires_at) = self
            .portal_sessions
            .seal(&*self.platform, &seat, self.now())?;
        let remember = self.portal_sessions.remember_person(
            &*self.platform,
            &event.event_id,
            id,
            event.expires_at.saturating_mul(1000),
        )?;
        Ok(ApiResponse::ok(
            json!({"token":token,"expiresAt":expires_at,"eventId":event.event_id,"remember":remember}),
        ))
    }
    pub(crate) fn enter_room(&self, request: &ApiRequest) -> Result<ApiResponse> {
        let body = object(request.body.as_ref())?;
        let input = text(body.get("ticket"), "ticket", 128)?;
        let short = input.len() == 8;
        let now = self.now();
        let window = now.div_euclid(300_000);
        let (last, failures): (i64, usize) = self
            .store
            .setting("entrance-limit")?
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or((window, 0));
        if short && !membership::code_allowed(last, failures, now) {
            bail!(429, "Try again in five minutes.");
        }
        let matches = |p: &Pass| {
            membership::transferable(p.expires, now, false)
                && if short {
                    p.code == input.to_ascii_uppercase()
                } else {
                    p.link == input
                }
        };
        for mut room in self.store.rooms()? {
            let personal = room
                .people
                .iter()
                .position(|p| p.transfer.as_ref().is_some_and(matches));
            if personal.is_none() && !(room.open && matches(&room.door)) {
                continue;
            }
            let event = self.store.event(&room.event)?;
            if ended(&event, now) {
                bail!(410, "The event is over.");
            }
            let member = if self.participants_need_identity()? {
                let session = if crate::members::is_member_session(&request.token) {
                    Some(self.participating_member(&request.token)?)
                } else {
                    None
                };
                if let Some(session) = session.filter(|s| s.member.entrances.contains(&room.event))
                {
                    Some(session.member.member_id)
                } else {
                    let pass = personal
                        .and_then(|i| room.people[i].transfer.as_ref())
                        .unwrap_or(&room.door);
                    return Ok(ApiResponse::ok(
                        json!({"signIn":format!("tcin1.{}",pass.link)}),
                    ));
                }
            } else {
                None
            };
            let id = if let Some(index) = personal {
                let p = &mut room.people[index];
                if p.member != member {
                    bail!(403, "Use the same company account.");
                }
                p.transfer = None;
                p.id.clone()
            } else {
                let client = text(body.get("clientId"), "clientId", 100)?;
                if client.len() < 32 {
                    bail!(400, "A random browser identifier is required.");
                }
                let client = sha256_hex(&client);
                let previous = room
                    .people
                    .iter()
                    .find(|p| p.member == member && (member.is_some() || p.client == client));
                if let Some(person) = previous {
                    person.id.clone()
                } else {
                    membership::admission(room.open, ended(&event, now), room.people.len())?;
                    if body
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| name.trim().is_empty())
                    {
                        return Ok(ApiResponse::ok(json!({"needsName":true})));
                    }
                    let name = text(body.get("name"), "name", 50)?;
                    let id = identifier(&*self.platform, now);
                    let mut person = Person {
                        id: id.clone(),
                        client,
                        name,
                        team: None,
                        waiting: None,
                        member,
                        transfer: None,
                    };
                    let teams = self.store.teams(&room.event)?;
                    room.add(&mut person, &teams, started(&event, now))?;
                    room.people.push(person);
                    id
                }
            };
            self.store.save_room(&room)?;
            return self.personal_session(&event, &id);
        }
        if short {
            let failures = if last == window { failures + 1 } else { 1 };
            self.store.put_setting(
                "entrance-limit",
                &serde_json::to_string(&(window, failures))?,
            )?;
        }
        // A normal response commits the shared budget even on a replicated host.
        Ok(ApiResponse::new(
            422,
            json!({"kind":"invalid_ticket","message":"This link or code is unavailable."}),
        ))
    }
}
