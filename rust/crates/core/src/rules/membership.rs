//! Admission and invitation decisions for a shared organization.
use crate::{
    bail,
    error::Result,
    front::Role,
    identity::Identity,
    members::{Member, Place},
};

pub(crate) fn lifetime(hours: i64) -> Result<()> {
    if !(1..=720).contains(&hours) {
        bail!(400, "An invitation is valid for 1 to 720 hours.");
    }
    Ok(())
}

pub(crate) fn entrance(organizer: bool, door: Role) -> Result<()> {
    if organizer != (door == Role::Admin) {
        bail!(403, "wrong_invitation" => "This invitation is for the other application: organizers and participants sign in at different addresses.");
    }
    Ok(())
}

pub(crate) fn same_provider(current: &Identity, identity: &Identity) -> Result<()> {
    if (&current.issuer, &current.client_id) != (&identity.issuer, &identity.client_id) {
        bail!(409, "identity_changed" => "The organization changed its identity provider. Sign in again.");
    }
    Ok(())
}

pub(crate) fn join_team(member: &mut Member, place: &Place) -> Result<()> {
    if member.teams.iter().any(|it| it.event_id == place.event_id) {
        bail!(409, "already_in_event" => "You already play for another team of this event. Ask the organizers to move you.");
    }
    member.teams.push(place.clone());
    Ok(())
}

pub(crate) fn invitations(
    event_id: &str,
    mut ids: Vec<String>,
    mut wanted: Option<Vec<String>>,
    per_team: Option<usize>,
) -> Result<Vec<Option<Place>>> {
    let chosen = |team_id: &String| match &mut wanted {
        None => true,
        Some(wanted) => {
            let before = wanted.len();
            wanted.retain(|id| id != team_id);
            wanted.len() < before
        }
    };

    ids.retain(chosen);
    if ids.is_empty() || wanted.is_some_and(|wanted| !wanted.is_empty()) {
        bail!(404, "Team not found in this event.");
    }
    let each = per_team.unwrap_or(1);
    if !(1..=50).contains(&each) {
        bail!(400, "Invite 1 to 50 people for each team at once.");
    }
    let mut places = Vec::new();
    for team_id in ids {
        let place = Place {
            event_id: event_id.to_owned(),
            team_id,
        };
        places.extend(std::iter::repeat_n(Some(place), each));
    }
    Ok(places)
}

pub(crate) fn leave_team(member: &mut Member, team_id: &str) -> Result<()> {
    if !member.plays_for(team_id) {
        bail!(404, "This person does not play for that team.");
    }
    member.teams.retain(|place| place.team_id != team_id);
    Ok(())
}

pub(crate) fn withdraw(used: bool, revoked: bool) -> Result<bool> {
    if used {
        bail!(
            409,
            "This invitation was used. Show the person out instead."
        );
    }

    Ok(!revoked)
}

pub(crate) fn another_owner(found: bool) -> Result<()> {
    if !found {
        bail!(409, "last_owner" => "Invite another owner first: the organization would be left without one.");
    }

    Ok(())
}

/// Everyone follows the same admission path. The caller supplies a shuffled
/// position for each person, never a source of randomness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry<'a> {
    Choose(Option<&'a str>),
    Roster(Option<&'a str>, bool),
    Draw(Option<usize>),
    Host(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Assignment<'a> {
    Team(&'a str),
    Waiting(&'static str),
}

pub(crate) fn assign<'a>(
    teams: &[&'a str],
    started: bool,
    entry: Entry<'a>,
) -> Result<Assignment<'a>> {
    use Assignment::*;
    use Entry::*;
    if started && !matches!(entry, Host(_)) {
        return match entry {
            Choose(Some(_)) | Draw(Some(_)) => Err(crate::error::refuse(
                409,
                "Only the organizer can move people after the start.",
            )),
            _ => Ok(Waiting("late")),
        };
    }
    let requested = match entry {
        Choose(None) => return Ok(Waiting("choose")),
        Roster(_, true) => return Ok(Waiting("claimed")),
        Roster(None, _) => return Ok(Waiting("unknown")),
        Draw(None) => return Ok(Waiting("draw")),
        Draw(Some(position)) if !teams.is_empty() => teams[position % teams.len()],
        Draw(Some(_)) => bail!(422, "Select at least one team."),
        Host(team) | Choose(Some(team)) | Roster(Some(team), _) => team,
    };
    if !teams.contains(&requested) {
        bail!(422, "Choose a team of this event.");
    }
    Ok(Team(requested))
}

pub(crate) fn may_choose(mode: &str, live: bool, ended: bool) -> bool {
    mode == "choose" && !live && !ended
}

pub(crate) fn may_draw(mode: &str, live: bool, ended: bool) -> bool {
    mode == "draw" && !live && !ended
}

pub(crate) fn absent_teams<'a>(
    teams: &[&'a str],
    assigned: &[&str],
    confirmed: bool,
) -> Result<Vec<&'a str>> {
    if assigned.is_empty() {
        bail!(409, "Assign at least one team.");
    }
    let absent: Vec<_> = teams
        .iter()
        .copied()
        .filter(|team| !assigned.contains(team))
        .collect();
    if !confirmed && !absent.is_empty() {
        bail!(409, "Confirm excluding empty teams.");
    }
    Ok(absent)
}

pub(crate) fn group_count(people: usize, size: Option<usize>, count: usize) -> Result<usize> {
    let groups = match size {
        Some(0) => 0,
        Some(n) => people.div_ceil(n),
        None => count,
    };
    if !(1..=40).contains(&groups) || people == 0 {
        bail!(422, "Choose 1 to 40 teams after people arrive.");
    }
    Ok(groups)
}

pub(crate) fn admission(open: bool, ended: bool, people: usize) -> Result<()> {
    if ended || !open {
        bail!(410, "The entrance is closed.");
    }
    if people >= 500 {
        bail!(409, "The event is full.");
    }
    Ok(())
}

pub(crate) fn transferable(expires: i64, now: i64, used: bool) -> bool {
    !used && now < expires
}

/// One budget across *all* addresses for a tenant. Only failures consume it.
pub(crate) fn code_allowed(window: i64, failures: usize, now: i64) -> bool {
    now.div_euclid(300_000) > window || failures < 240
}

#[cfg(test)]
mod entrance_tests {
    use super::*;
    use Assignment::*;
    use Entry::*;
    #[test]
    fn everyone_has_one_outcome() {
        let teams = ["赤", "青", "緑"];
        let place = |entry| assign(&teams, false, entry).expect("valid");
        assert_eq!(place(Roster(None, false)), Waiting("unknown"));
        assert_eq!(place(Roster(Some("青"), true)), Waiting("claimed"));
        assert_eq!(place(Roster(Some("青"), false)), Team("青"));
        assert_eq!(place(Choose(Some("赤"))), Team("赤"));
        assert_eq!(
            assign(&teams, true, Choose(None)).expect("late"),
            Waiting("late")
        );
        assert!(assign(&teams, true, Choose(Some("青"))).is_err());
        assert!(assign(&teams, true, Host("青")).is_ok());
        assert!(assign(&teams, false, Host("foreign")).is_err());
        let draw = || [4, 3, 0, 1, 2].map(|n| place(Draw(Some(n))));
        assert_eq!(draw(), draw());
        assert_eq!(
            draw(),
            [Team("青"), Team("赤"), Team("赤"), Team("青"), Team("緑")]
        );
        assert!(!transferable(600000, 600000, false));
        assert!(!transferable(600000, 1, true));
        assert!(transferable(600000, 599999, false));
        assert!(admission(false, false, 0).is_err());
        assert!(admission(true, true, 0).is_err());
        assert!(admission(true, false, 120).is_ok());
    }
    #[test]
    fn one_budget_even_with_many_clients() {
        for attempts in 0..240 {
            assert!(code_allowed(0, attempts, 299999));
        }
        assert!(!code_allowed(0, 240, 299999));
        assert!(code_allowed(0, 240, 300000));
    }
}
