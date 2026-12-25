//! The participant's view of stack events: public resource identity and lifecycle status only,
//! never properties, reasons or physical IDs.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::{insert_some, iso, safe_integer, sha256_hex};
use tenkacloud_core::object;

use crate::aws::StackEvent;
use crate::validate::made_of;

const OPERATIONS: [&str; 7] = [
    "CREATE",
    "UPDATE",
    "DELETE",
    "ROLLBACK",
    "IMPORT",
    "IMPORT_ROLLBACK",
    "UPDATE_ROLLBACK",
];
const PHASES: [&str; 5] = [
    "IN_PROGRESS",
    "COMPLETE",
    "FAILED",
    "SKIPPED",
    "COMPLETE_CLEANUP_IN_PROGRESS",
];

fn lifecycle(status: &str) -> bool {
    OPERATIONS.iter().any(|operation| {
        status
            .strip_prefix(operation)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(|phase| PHASES.contains(&phase))
    })
}

fn resource_type(value: &str) -> bool {
    let parts: Vec<&str> = value.split("::").collect();
    parts.len() == 3 && parts.iter().all(|part| made_of(part, 1..=usize::MAX, ""))
}

fn level(status: &str) -> &'static str {
    if status.ends_with("FAILED") {
        "error"
    } else if status.ends_with("COMPLETE") {
        "success"
    } else {
        "info"
    }
}

pub(crate) struct LogView {
    cursor: String,
    entries: Vec<Value>,
}

impl LogView {
    /// `events` are newest first, as CloudFormation returns them.
    pub(crate) fn new(events: &[StackEvent]) -> Self {
        let mut entries: Vec<(i64, Value)> = events
            .iter()
            .rev()
            .filter_map(|event| {
                let at = event.timestamp?;
                let (logical, kind, status) =
                    (&event.logical_id, &event.resource_type, &event.status);
                if !made_of(logical, 1..=128, "_-") || !resource_type(kind) || !lifecycle(status) {
                    return None;
                }
                let timestamp = iso(at);
                let message = format!("{logical} ({kind}): {status}");
                let id = sha256_hex(json!([event.event_id, timestamp, message]).to_string());
                let entry = json!({
                    "id": id,
                    "timestamp": timestamp,
                    "source": "deployment",
                    "level": level(status),
                    "message": message,
                });
                Some((at, entry))
            })
            .collect();
        // Stable, so equal timestamps keep the provider's chronology.
        entries.sort_by_key(|(at, _)| *at);
        let entries: Vec<Value> = entries.into_iter().map(|(_, entry)| entry).collect();
        let cursor = if entries.is_empty() {
            String::new()
        } else {
            sha256_hex(Value::from(entries.clone()).to_string())
        };
        Self { cursor, entries }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub page_token: Option<String>,
    pub offset: usize,
}

fn invalid_cursor() -> Fault {
    Fault::internal("Invalid deployment log cursor.")
}

impl Cursor {
    pub(crate) fn parse(job_id: &str, token: Option<&str>) -> Result<Self> {
        let Some(token) = token else {
            return Ok(Self::default());
        };
        if !made_of(token, 1..=4096, "_-") {
            return Err(invalid_cursor());
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| invalid_cursor())?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_cursor())?;
        let offset = value
            .get("offset")
            .and_then(safe_integer)
            .and_then(|offset| usize::try_from(offset).ok())
            .ok_or_else(invalid_cursor)?;
        let page_token = match value.get("pageToken") {
            None => None,
            Some(Value::String(token)) if !token.is_empty() => Some(token.clone()),
            Some(_) => return Err(invalid_cursor()),
        };
        if value.get("jobId").and_then(Value::as_str) != Some(job_id) {
            return Err(invalid_cursor());
        }
        Ok(Self { page_token, offset })
    }

    fn encode(&self, job_id: &str) -> String {
        let mut value = object!({ "jobId": job_id, "offset": self.offset });
        insert_some(&mut value, "pageToken", self.page_token.clone());
        URL_SAFE_NO_PAD.encode(Value::Object(value).to_string())
    }
}

/// At most `limit` entries from `cursor`, and a token when more follow here or on the next page.
pub(crate) fn page(
    job_id: &str,
    view: LogView,
    cursor: Cursor,
    limit: usize,
    following: Option<String>,
) -> Result<Value> {
    let total = view.entries.len();
    if cursor.offset > total {
        return Err(invalid_cursor());
    }
    let end = cursor.offset.saturating_add(limit).min(total);
    let entries: Vec<Value> = view.entries[cursor.offset..end].to_vec();
    let next = if end < total {
        Some(Cursor {
            page_token: cursor.page_token,
            offset: end,
        })
    } else {
        following.map(|token| Cursor {
            page_token: Some(token),
            offset: 0,
        })
    };
    let mut result = object!({ "cursor": view.cursor, "entries": entries });
    let token = next.map(|next| next.encode(job_id));
    insert_some(&mut result, "nextToken", token);
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: Option<&str>, logical: &str, kind: &str, status: &str, at: i64) -> StackEvent {
        StackEvent {
            event_id: id.map(str::to_owned),
            stack_id: Some("s".into()),
            logical_id: logical.into(),
            resource_type: kind.into(),
            status: status.into(),
            timestamp: Some(at),
            ..StackEvent::default()
        }
    }

    fn view() -> LogView {
        let parameter = "AWS::SSM::Parameter";
        LogView::new(&[
            event(Some("e3"), "Role", "AWS::IAM::Role", "CREATE_FAILED", 2000),
            event(Some("e2"), "Param", parameter, "CREATE_COMPLETE", 1000),
            event(None, "Param", parameter, "CREATE_IN_PROGRESS", 1000),
            event(Some("x"), "a secret", parameter, "CREATE_COMPLETE", 1000),
            event(Some("x"), "Param", "Custom::Secret", "CREATE_COMPLETE", 1),
            event(Some("x"), "Param", parameter, "DELETE_reason", 1),
        ])
    }

    // Identifiers and tokens equal those already held by open participant portals.
    #[test]
    fn pages_keep_identifiers_order_and_tokens() {
        let first = page(
            "job-1",
            view(),
            Cursor {
                page_token: Some("page".into()),
                offset: 0,
            },
            1,
            Some("next".into()),
        )
        .unwrap();
        let next = r#"{"jobId":"job-1","offset":1,"pageToken":"page"}"#;
        let next = URL_SAFE_NO_PAD.encode(next);
        assert_eq!(
            first.to_string(),
            r#"{"cursor":"61d1c62d1b8f38428e4f0fd3cf75bbd5eee8a82dea14a0723e222c0f21e1fcd4","entries":[{"id":"c6ac884e59d64277978242c80feaf9092ae010bacab4e276fd1e289158ea5606","timestamp":"1970-01-01T00:00:01.000Z","source":"deployment","level":"info","message":"Param (AWS::SSM::Parameter): CREATE_IN_PROGRESS"}],"nextToken":"NEXT"}"#
                .replace("NEXT", &next)
        );
        let token = first["nextToken"].as_str();
        let cursor = Cursor::parse("job-1", token).unwrap();
        assert_eq!(cursor.offset, 1);
        let last = page("job-1", view(), cursor, 100, Some("next".into())).unwrap();
        let messages: Vec<&str> = last["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["message"].as_str().unwrap())
            .collect();
        assert_eq!(
            messages,
            [
                "Param (AWS::SSM::Parameter): CREATE_COMPLETE",
                "Role (AWS::IAM::Role): CREATE_FAILED"
            ]
        );
        assert_eq!(
            last["nextToken"],
            "eyJqb2JJZCI6ImpvYi0xIiwib2Zmc2V0IjowLCJwYWdlVG9rZW4iOiJuZXh0In0"
        );
        assert!(Cursor::parse("job-2", token).is_err());
        for token in ["", "****", "e30", "bm90IGpzb24"] {
            assert!(Cursor::parse("job-1", Some(token)).is_err(), "{token}");
        }
    }
}
