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
