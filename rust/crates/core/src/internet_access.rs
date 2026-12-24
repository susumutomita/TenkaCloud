//! Catalog Internet requests, the organizer's approvals, and the seam network adapters read.
//!
//! A request in a catalog is review material. Only a stored approval of the same pinned snapshot
//! may become a packet permission.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv6Addr};
use std::rc::Rc;

use serde_json::{Value, json};

use crate::api::{ApiRequest, ApiResponse};
use crate::db::text;
use crate::domain::HostingDomain;
use crate::engine::{InternetAccessGrant, NetworkRetention, NetworkState};
use crate::error::{Result, refuse};
use crate::js::{iso, parse_date, safe_integer, trim};
use crate::model::{DefinitionKind, HostedEvent, Job, JobStatus, definition_kind};
use crate::store::HostStore;
use crate::{bail, fail, params};

const UNAVAILABLE: &str = "Internet exceptions need the isolated native network adapter.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternetRequest {
    pub id: String,
    pub service: String,
    pub destination: String,
    pub port: u16,
    pub purpose: String,
}

/// Conservative subset of the IANA special-purpose registries, not a reachability proof.
fn excluded(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            matches!(a, 0 | 10 | 127 | 224..=255)
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192
                    && (b == 168 || (b == 0 && matches!(c, 0 | 2)) || (b == 88 && c == 99)))
                || (a == 198 && (matches!(b, 18 | 19) || (b == 51 && c == 100)))
                || (a == 203 && b == 0 && c == 113)
        }
        IpAddr::V6(address) => {
            let bits = address.to_bits();
            let inside =
                |network: Ipv6Addr, prefix: u32| (bits ^ network.to_bits()) >> (128 - prefix) == 0;
            !inside(Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0), 3)
                || inside(Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23)
                || inside(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32)
                || inside(Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16)
                || inside(Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20)
        }
    }
}

/// Request syntax only; public host/LAN routes still need a live protection check.
fn destination(value: Option<&Value>) -> Result<String> {
    let Some(value) = value.and_then(Value::as_str) else {
        fail!("Internet requests need an exact IP address.");
    };
    match value.parse::<IpAddr>() {
        Ok(address) if !excluded(address) => Ok(address.to_string()),
        _ => fail!("Internet requests cannot name private, special, wildcard or routed ranges."),
    }
}

fn named(value: &str, max: usize, first: fn(&u8) -> bool, rest: fn(&u8) -> bool) -> bool {
    let bytes = value.as_bytes();
    (1..=max).contains(&bytes.len()) && first(&bytes[0]) && bytes.iter().all(rest)
}

/// At most eight service-scoped, exact-address TCP requests, without DNS.
pub fn normalize_internet_access(value: Option<&Value>) -> Result<Option<Vec<InternetRequest>>> {
    let Some(value) = value else { return Ok(None) };
    let Some(entries) = value
        .as_array()
        .filter(|entries| (1..=8).contains(&entries.len()))
    else {
        fail!("runtime.internetAccess must contain 1-8 requests.");
    };
    let mut ids = HashSet::new();
    let mut tuples = HashSet::new();
    let mut requests = Vec::with_capacity(entries.len());
    for raw in entries {
        let Some(entry) = raw.as_object() else {
            fail!("Invalid Internet access request.")
        };
        let known = ["destination", "id", "port", "purpose", "service"];
        let field = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or("");
        let slug = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let (id, service, purpose) = (field("id"), field("service"), field("purpose"));
        let port = entry
            .get("port")
            .and_then(safe_integer)
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0);
        let valid = entry.len() == known.len()
            && known.iter().all(|key| entry.contains_key(*key))
            && named(id, 64, slug, |byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-'
            })
            && named(service, 128, u8::is_ascii_alphanumeric, |byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
            })
            && !trim(purpose).is_empty()
            && purpose.len() <= 512
            && ids.insert(id.to_owned());
        let Some(port) = port.filter(|_| valid) else {
            fail!("Internet requests need unique IDs, one service, one TCP port and a purpose.");
        };
        let destination = destination(entry.get("destination"))?;
        if !tuples.insert(format!("{service}/{destination}/{port}")) {
            fail!("Duplicate Internet access destination.");
        }
        requests.push(InternetRequest {
            id: id.to_owned(),
            service: service.to_owned(),
            destination,
            port,
            purpose: trim(purpose).to_owned(),
        });
    }
    Ok(Some(requests))
}

pub(crate) fn create_table(store: &HostStore) -> Result<()> {
    store.database.exec(
        "CREATE TABLE IF NOT EXISTS host_internet_grants (
          event_id TEXT NOT NULL REFERENCES host_events(id) ON DELETE CASCADE,
          problem_id TEXT NOT NULL, body TEXT NOT NULL,
          PRIMARY KEY(event_id, problem_id)
        ) STRICT;",
    )
}

fn checked_grant(grant: InternetAccessGrant) -> Result<InternetAccessGrant> {
    let ids = &grant.request_ids;
    let valid = !grant.event_id.is_empty()
        && !grant.problem_id.is_empty()
        && !grant.definition_digest.is_empty()
        && (1..=8).contains(&ids.len())
        && ids.iter().all(|id| !id.is_empty())
        && ids.is_sorted_by(|left, right| left < right)
        && grant.granted_at.ends_with('Z')
        && parse_date(&grant.granted_at).is_some();
    if !valid {
        fail!("Stored Internet grant is invalid.");
    }
    Ok(grant)
}

pub(crate) fn internet_grant(
    store: &HostStore,
    event_id: &str,
    problem_id: &str,
) -> Result<Option<InternetAccessGrant>> {
    let rows = store.database.query(
        "SELECT body FROM host_internet_grants WHERE event_id=? AND problem_id=?",
        params![event_id, problem_id],
    )?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let grant: InternetAccessGrant = checked_grant(serde_json::from_str(text(row, 0)?)?)?;
    if grant.event_id != event_id || grant.problem_id != problem_id {
        fail!("Internet grant ownership changed.");
    }
    Ok(Some(grant))
}

fn put_grant(store: &HostStore, grant: &InternetAccessGrant) -> Result<()> {
    let grant = checked_grant(grant.clone())?;
    store.database.query(
        "INSERT INTO host_internet_grants(event_id,problem_id,body) VALUES(?,?,?) ON CONFLICT(event_id,problem_id) DO UPDATE SET body=excluded.body",
        params![&grant.event_id, &grant.problem_id, serde_json::to_string(&grant)?],
    )?;
    Ok(())
}

struct Declared {
    problem_id: String,
    name: String,
    /// Absent for a definition that was not taken from a pinned catalog snapshot.
    digest: Option<String>,
    requests: Vec<InternetRequest>,
}

fn declared(event: &HostedEvent) -> Result<Vec<Declared>> {
    let mut result = Vec::new();
    for problem in &event.problems {
        if definition_kind(&problem.definition)? != DefinitionKind::Compose {
            continue;
        }
        let definition: Value = serde_json::from_str(&problem.definition)?;
        let raw = definition.pointer("/problem/internetAccess");
        if let Some(requests) = normalize_internet_access(raw)? {
            let digest = definition
                .pointer("/catalogSnapshot/digest")
                .and_then(Value::as_str);
            result.push(Declared {
                problem_id: problem.problem_id.clone(),
                name: problem.name.clone(),
                digest: digest
                    .filter(|digest| !digest.is_empty())
                    .map(str::to_owned),
                requests,
            });
        }
    }
    Ok(result)
}

impl HostingDomain {
    pub(crate) async fn internet_route(
        &self,
        event: &HostedEvent,
        parts: &[&str],
        request: &ApiRequest,
    ) -> Result<ApiResponse> {
        let problems = declared(event)?;
        if parts.is_empty() && request.method == "GET" {
            return self.internet_view(event, &problems);
        }
        let problem = match parts {
            [id] => problems.iter().find(|problem| problem.problem_id == *id),
            _ => None,
        };
        let Some(problem) = problem else {
            bail!(404, "Unknown event Internet request.")
        };
        match request.method.as_str() {
            "PUT" => {
                self.approve_internet(event, problem, request.body.as_ref())
                    .await
            }
            "DELETE" => {
                let (event_id, problem_id) = (&event.event_id, &problem.problem_id);
                let revoke = || {
                    let sql = "DELETE FROM host_internet_grants WHERE event_id=? AND problem_id=?";
                    self.store
                        .database
                        .query(sql, params![event_id, problem_id])
                        .map(drop)
                };
                if self.engine.supports_internet_updates() {
                    self.engine
                        .update_internet_access(event_id, problem_id, &revoke, true)
                        .await?;
                } else {
                    revoke()?;
                }
                Ok(ApiResponse::ok(json!({ "ok": true })))
            }
            _ => bail!(404, "Unknown Internet access operation."),
        }
    }

    fn internet_view(&self, event: &HostedEvent, problems: &[Declared]) -> Result<ApiResponse> {
        let mut entries = Vec::new();
        for problem in problems {
            let grant = internet_grant(&self.store, &event.event_id, &problem.problem_id)?
                .filter(|grant| Some(&grant.definition_digest) == problem.digest.as_ref())
                .map(|grant| {
                    json!({ "requestIds": grant.request_ids, "grantedAt": grant.granted_at })
                });
            let requests: Vec<Value> = problem
                .requests
                .iter()
                .map(|request| {
                    json!({
                        "id": request.id,
                        "service": request.service,
                        "port": request.port,
                        "purpose": request.purpose,
                        "address": request.destination,
                    })
                })
                .collect();
            entries.push(json!({
                "problemId": problem.problem_id,
                "name": problem.name,
                "requests": requests,
                "grant": grant,
            }));
        }
        let mut view = self
            .engine
            .internet_access_availability()
            .unwrap_or_else(|| json!({ "available": false, "reason": UNAVAILABLE }));
        view["problems"] = entries.into();
        Ok(ApiResponse::ok(view))
    }

    async fn approve_internet(
        &self,
        event: &HostedEvent,
        problem: &Declared,
        body: Option<&Value>,
    ) -> Result<ApiResponse> {
        let selected = body
            .and_then(Value::as_object)
            .filter(|body| body.len() == 1)
            .and_then(|body| body.get("requestIds"))
            .and_then(Value::as_array)
            .and_then(|ids| ids.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .filter(|ids| {
                (1..=8).contains(&ids.len())
                    && ids.iter().collect::<HashSet<_>>().len() == ids.len()
                    && ids
                        .iter()
                        .all(|id| problem.requests.iter().any(|request| request.id == *id))
            });
        let Some(mut selected) = selected else {
            bail!(400, "Select unique declared Internet requests.");
        };
        let Some(digest) = &problem.digest else {
            bail!(409, "Internet approval requires a pinned catalog snapshot.");
        };
        selected.sort_unstable();
        let addresses: Vec<String> = problem
            .requests
            .iter()
            .filter(|request| selected.contains(&request.id.as_str()))
            .map(|request| request.destination.clone())
            .collect();
        self.engine
            .check_internet_access(&addresses)
            .map_err(|error| refuse(409, error.to_string()))?;
        if !self.engine.supports_internet_updates() {
            bail!(409, "{UNAVAILABLE}");
        }
        let grant = InternetAccessGrant {
            event_id: event.event_id.clone(),
            problem_id: problem.problem_id.clone(),
            definition_digest: digest.clone(),
            request_ids: selected.into_iter().map(str::to_owned).collect(),
            granted_at: iso(self.now()),
        };
        let persist = || put_grant(&self.store, &grant);
        self.engine
            .update_internet_access(&event.event_id, &problem.problem_id, &persist, false)
            .await?;
        Ok(ApiResponse::ok(
            json!({ "requestIds": grant.request_ids, "grantedAt": grant.granted_at }),
        ))
    }
}

/// How often each job's network adapter retained a stopped runtime instead of losing it.
pub(crate) type Retentions = std::cell::RefCell<std::collections::HashMap<String, u64>>;

/// The host ledger as a network adapter sees it.
pub(crate) struct NetworkLedger {
    pub(crate) store: Rc<HostStore>,
    pub(crate) retentions: Rc<Retentions>,
}

impl NetworkState for NetworkLedger {
    fn internet_grant(
        &self,
        event_id: &str,
        problem_id: &str,
    ) -> Result<Option<InternetAccessGrant>> {
        internet_grant(&self.store, event_id, problem_id)
    }
    fn jobs(&self) -> Result<Vec<Job>> {
        self.store.all_jobs()
    }
    fn retain(&self, updates: &[NetworkRetention]) -> Result<()> {
        self.store.transaction(|| {
            for update in updates {
                let mut job = self.store.job(&update.job_id)?;
                job.unit = Some(update.unit.clone());
                if let Some(status) = update.status {
                    job.status = status;
                }
                if update.error.is_some() {
                    job.error.clone_from(&update.error);
                }
                self.store.put_job(&job)?;
            }
            Ok(())
        })?;
        let mut retentions = self.retentions.borrow_mut();
        for update in updates
            .iter()
            .filter(|update| update.status == Some(JobStatus::Stopped))
        {
            *retentions.entry(update.job_id.clone()).or_default() += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(destination: &str) -> Value {
        json!([{ "id": "ntp", "service": "app", "destination": destination, "port": 443,
            "purpose": " time " }])
    }

    #[test]
    fn only_exact_public_unicast_addresses_can_be_requested() {
        let normalized = |address: &str| {
            normalize_internet_access(Some(&request(address)))
                .ok()
                .flatten()
                .map(|requests| requests[0].destination.clone())
        };
        assert_eq!(normalized("8.8.8.8").as_deref(), Some("8.8.8.8"));
        assert_eq!(
            normalized("2606:4700:0::1").as_deref(),
            Some("2606:4700::1")
        );
        for special in [
            "10.0.0.1",
            "169.254.1.1",
            "192.0.2.1",
            "239.1.1.1",
            "fd00::1",
            "::1",
            "2001:db8::1",
            "2002::1",
            "8.8.8.0/24",
            "example.com",
        ] {
            assert_eq!(normalized(special), None, "{special}");
        }
    }
}
