//! Network permissions and scoring endpoints.
use crate::bail;
use crate::cloud::{EndpointSlot, public_endpoint_url};
use crate::error::Result;
use crate::internet_access::InternetRequest;
use crate::model::Gate;
use std::collections::HashSet;

pub(crate) struct Approval<'a> {
    pub digest: &'a str,
    pub ids: Vec<&'a str>,
    pub addresses: Vec<String>,
}

pub(crate) fn approval<'a>(
    selected: Option<Vec<&'a str>>,
    requests: &[InternetRequest],
    digest: Option<&'a str>,
) -> Result<Approval<'a>> {
    let selected = selected.filter(|ids| {
        (1..=8).contains(&ids.len())
            && ids.iter().collect::<HashSet<_>>().len() == ids.len()
            && ids
                .iter()
                .all(|id| requests.iter().any(|request| request.id == *id))
    });
    let Some(mut selected) = selected else {
        bail!(400, "Select unique declared Internet requests.");
    };
    let Some(digest) = digest else {
        bail!(409, "Internet approval requires a pinned catalog snapshot.");
    };
    selected.sort_unstable();
    let addresses: Vec<String> = requests
        .iter()
        .filter(|request| selected.contains(&request.id.as_str()))
        .map(|request| request.destination.clone())
        .collect();

    Ok(Approval {
        digest,
        ids: selected,
        addresses,
    })
}

pub(crate) fn endpoint(
    endpoints: &[EndpointSlot],
    slot: &str,
    value: Option<&str>,
) -> Result<bool> {
    let Some(declared) = endpoints.iter().find(|entry| entry.slot == slot) else {
        bail!(404, "unknown_slot" => "Unknown endpoint slot.");
    };
    if !declared.overridable && value.is_some() {
        bail!(409, "slot_not_overridable" => "This endpoint cannot be overridden.");
    }

    let Some(value) = value else { return Ok(false) };
    let Some(public) = public_endpoint_url(value) else {
        bail!(400, "invalid_url" => "A public HTTP(S) URL is required.");
    };
    Ok(public.domain().is_none())
}
pub(crate) fn scoring_active(gate: Gate) -> Result<()> {
    if gate != Gate::Ok {
        bail!(409, "scoring_not_active" => "Scoring is not active.");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::SlotDefault;
    #[test]
    fn an_approval_sorts_ids_but_checks_addresses_in_declaration_order() -> Result<()> {
        let request = |id: &str, address: &str| InternetRequest {
            id: id.into(),
            service: "web".into(),
            destination: address.into(),
            port: 443,
            purpose: "feed".into(),
        };
        let requests = [request("z", "8.8.8.8"), request("a", "9.9.9.9")];
        let plan = approval(Some(vec!["z", "a"]), &requests, Some("pin"))?;
        assert_eq!(plan.ids, ["a", "z"]);
        assert_eq!(plan.addresses, ["8.8.8.8", "9.9.9.9"]);
        Ok(())
    }
    #[test]
    fn only_public_urls_can_override_a_slot() {
        let slots = [EndpointSlot {
            slot: "web".into(),
            overridable: true,
            default: SlotDefault {
                from: "output".into(),
                key: "Url".into(),
                append_path: None,
            },
            label: None,
            description: None,
        }];
        assert_eq!(
            endpoint(&slots, "web", Some("https://example.org")),
            Ok(false)
        );
        assert_eq!(endpoint(&slots, "web", Some("https://8.8.8.8")), Ok(true));
        assert!(endpoint(&slots, "web", Some("http://localhost")).is_err());
    }
}
