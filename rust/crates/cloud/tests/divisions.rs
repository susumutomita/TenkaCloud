//! Divisions of people, people with an agent, and agents alone, and how the host judges their
//! recovery.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::collections::BTreeMap;

use serde_json::{Value, json};
use support::simulator::ACCOUNT;
use support::{Stage, refusal, request, run};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::iso;
use tenkacloud_core::model::Job;

const ID: &str = "hello-world-battle";
const INSTRUCTION: &str = "/portal/me/division/instruction";
const MINUTE: i64 = 60_000;

struct Seat {
    team_id: String,
    key: String,
    agent_key: Option<String>,
}

struct Field {
    stage: Stage,
    event: String,
    seats: BTreeMap<String, Seat>,
}

fn event(teams: &Value) -> Value {
    json!({
        "name": "Recovery", "teams": teams, "problems": [{ "problemId": ID }],
        "divisions": { "agentModel": "shared model", "agentBudget": "10 USD" },
    })
}

fn team(slug: &str, division: &str) -> Value {
    json!({ "internalSlug": slug, "awsAccountId": ACCOUNT, "division": division })
}

impl Field {
    /// Deployed and not started; a team is `(slug, division)`.
    async fn prepare(teams: &[(&str, &str)]) -> Result<Self> {
        let stage = Stage::battle().await?;
        stage.account().await?;
        let teams = teams.iter().map(|(slug, division)| team(slug, division));
        let created = stage
            .admin("POST", "/events", event(&teams.collect()))
            .await?
            .body;
        let id = created["eventId"].as_str().unwrap().to_owned();
        stage.deploy(&id).await?;
        let seat = |team: &Value| {
            let field = |name: &str| team[name].as_str().map(str::to_owned);
            let seat = Seat {
                team_id: field("teamId").unwrap(),
                key: field("teamLoginKey").unwrap(),
                agent_key: field("agentKey"),
            };
            (field("internalSlug").unwrap(), seat)
        };
        let seats = created["teams"].as_array().unwrap().iter().map(seat);
        Ok(Self {
            stage,
            event: id,
            seats: seats.collect(),
        })
    }
    fn person(&self, slug: &str) -> &str {
        &self.seats[slug].key
    }
    fn agent(&self, slug: &str) -> &str {
        self.seats[slug].agent_key.as_deref().unwrap()
    }
    fn job(&self, slug: &str) -> Job {
        let team = &self.seats[slug].team_id;
        let id = self.stage.store.job_id(&self.event, team, ID);
        self.stage.store.job(&id.unwrap().unwrap()).unwrap()
    }
    async fn sign_in(&self, key: &str, client: Value) -> Result<String> {
        let exchange = request("POST", "/portal/session", key, Some(client));
        let session = self.stage.host.participant(exchange).await?.body;
        Ok(session["token"].as_str().unwrap().to_owned())
    }
    /// What a browser or an agent sends after it signed in with this key.
    async fn call(
        &self,
        key: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        let token = self.sign_in(key, json!({})).await?;
        let request = request(method, path, &token, body);
        Ok(self.stage.host.participant(request).await?.body)
    }
    async fn refused(&self, key: &str, method: &str, path: &str, body: Value) -> (u16, String) {
        refusal(self.call(key, method, path, Some(body)).await).0
    }
    async fn division(&self, key: &str) -> Result<Value> {
        self.call(key, "GET", "/portal/me/division", None).await
    }
    async fn schedule(&self, body: Value) -> Result<()> {
        let path = format!("/events/{}/schedule", self.event);
        self.stage.admin("PATCH", &path, body).await.map(drop)
    }
    fn servers(&self, slug: &str) -> [(&'static str, String); 2] {
        let unit: Value = serde_json::from_str(self.job(slug).unit.as_deref().unwrap()).unwrap();
        let host = unit["outputs"]["Ec2HostHint"].as_str().unwrap();
        [
            ("frontend", format!("http://{host}")),
            ("api", format!("http://{host}:8080")),
        ]
    }
    async fn register(&self, slug: &str, key: &str) -> Result<()> {
        for (slot, url) in self.servers(slug) {
            let path = format!("/portal/me/problems/{ID}/endpoints/{slot}");
            let body = Some(json!({ "url": url }));
            self.call(key, "POST", &path, body).await?;
        }
        Ok(())
    }
    /// Observes this many minutes, each once, and finishes them.
    async fn observe(&self, minutes: usize) -> Result<()> {
        for _ in 0..minutes {
            self.stage.host.uptime_tick().await?;
            self.stage.advance(MINUTE);
        }
        Ok(())
    }
    async fn judged(&self, slug: &str) -> Result<Value> {
        let path = format!("/events/{}", self.event);
        let detail = self.stage.admin("GET", &path, Value::Null).await?.body;
        let teams = detail["teams"].as_array().unwrap();
        let team = teams.iter().find(|team| team["internalSlug"] == slug);
        Ok(team.unwrap()["recovery"][0].clone())
    }
    async fn verdict(&self, slug: &str) -> Result<String> {
        Ok(self.judged(slug).await?["verdict"]
            .as_str()
            .unwrap()
            .to_owned())
    }
}

#[test]
fn an_event_fixes_its_divisions_and_refuses_what_it_cannot_compare() {
    run(async {
        let stage = Stage::battle().await?;
        stage.account().await?;
        let changed = |key: &str, value: Value| {
            let mut body = event(&json!([team("one", "ai")]));
            body[key] = value;
            body
        };
        let mut without = event(&json!([team("one", "ai")]));
        without.as_object_mut().unwrap().remove("divisions");
        let both = json!([{ "problemId": ID }, { "problemId": "hello-world" }]);
        for (body, status, kind) in [
            (event(&json!([team("one", "robot")])), 400, "request_failed"),
            (without, 400, "request_failed"),
            (
                changed("divisions", json!({ "agentModel": "m" })),
                400,
                "request_failed",
            ),
            (
                changed("problems", both),
                422,
                "division_problem_unsupported",
            ),
        ] {
            let refused = refusal(stage.admin("POST", "/events", body.clone()).await);
            assert_eq!(refused.0, (status, kind.into()), "{body}");
        }
        let catalog = stage.admin("GET", "/host/catalog", Value::Null).await?.body;
        let offered = catalog["items"].as_array().unwrap().iter();
        let offered = offered.filter(|item| item["supportsDivisions"] == true);
        assert_eq!(
            offered.map(|item| &item["problemId"]).collect::<Vec<_>>(),
            [ID]
        );

        let f = Field::prepare(&[("h", "human"), ("p", "pair"), ("a", "ai")]).await?;
        let keys = ["h", "p", "a"].map(|slug| f.seats[slug].agent_key.is_some());
        assert_eq!(keys, [false, true, true]);
        let path = format!("/events/{}", f.event);
        let detail = f.stage.admin("GET", &path, Value::Null).await?.body;
        assert_eq!(detail["divisions"]["agentModel"], "shared model");
        assert!(!detail.to_string().contains(f.agent("p")));
        let detail = f
            .stage
            .admin(
                "GET",
                &format!("{path}?withTeamLoginKeys=true"),
                Value::Null,
            )
            .await?
            .body;
        assert!(detail.to_string().contains(f.agent("p")));
        Ok(())
    });
}

#[test]
fn people_of_the_ai_division_watch_and_only_its_agent_operates_during_play() {
    run(async {
        let f = Field::prepare(&[("h", "human"), ("p", "pair"), ("a", "ai")]).await?;
        let (person, agent) = (f.person("a"), f.agent("a"));
        let endpoint = format!("/portal/me/problems/{ID}/endpoints/frontend");
        let url = json!({ "url": f.servers("a")[0].1 });
        let read_only = || (403, "division_read_only".to_owned());
        let closed = |kind: &str| (409, kind.to_owned());
        let rename = json!({ "teamName": "renamed" });
        let gates = async |kind: &str| {
            assert_eq!(
                f.refused(agent, "POST", &endpoint, url.clone()).await,
                closed(kind)
            );
            let renaming = f
                .refused(agent, "PATCH", "/portal/me", rename.clone())
                .await;
            assert_eq!(renaming, closed(kind));
        };
        gates("scoring_not_started").await;
        for phase in 0..3 {
            for path in [
                "/portal/me",
                "/portal/me/division",
                "/portal/me/notifications",
                "/portal/me/score-events",
                "/portal/leaderboard",
                "/portal/leaderboard/score-events",
                &format!("/portal/me/problems/{ID}"),
                &format!("/portal/me/problems/{ID}/endpoints"),
                &format!("/portal/me/problems/{ID}/state"),
            ] {
                f.call(person, "GET", path, None).await?;
            }
            for (method, path) in [
                ("POST", endpoint.as_str()),
                ("DELETE", &endpoint),
                ("PATCH", "/portal/me"),
                ("POST", "/portal/me/submit-flag"),
                ("GET", "/portal/me/cli-credentials"),
                ("GET", "/portal/me/console-signin-url"),
                ("GET", "/portal/me/battle-attacks"),
                ("GET", "/portal/me/problems"),
                ("GET", "/portal/me/added-later"),
                ("GET", INSTRUCTION),
            ] {
                let refused = f.refused(person, method, path, json!({})).await;
                assert_eq!(refused, read_only(), "{method} {path}");
            }
            match phase {
                0 => f.stage.begin(&f.event).await?,
                1 => {
                    // The answers carry nothing to operate the server with, except for the agent.
                    let outputs = |page: &Value| page["problems"][0]["stackOutputs"].clone();
                    let page = f.call(person, "GET", "/portal/me", None).await?;
                    assert_eq!(outputs(&page), json!({}));
                    let page = f.call(agent, "GET", "/portal/me", None).await?;
                    assert!(outputs(&page)["Ec2HostHint"].is_string());
                    f.call(agent, "POST", &endpoint, Some(url.clone())).await?;
                    let lock = format!("/events/{}/lock-scoring", f.event);
                    f.stage.admin("POST", &lock, Value::Null).await?;
                    gates("scoring_locked").await;
                    f.stage.admin("DELETE", &lock, Value::Null).await?;
                    let end = format!("/events/{}/end", f.event);
                    f.stage.admin("POST", &end, Value::Null).await?;
                }
                _ => gates("scoring_ended").await,
            }
        }
        // No field of a request changes who is calling.
        let token = f.sign_in(person, json!({ "actor": "agent" })).await?;
        let body = json!({ "url": url["url"], "actor": "agent", "division": "pair" });
        let spoofed = request(
            "POST",
            &format!("{endpoint}?actor=agent"),
            &token,
            Some(body),
        );
        assert_eq!(
            refusal(f.stage.host.participant(spoofed).await).0,
            read_only()
        );
        Ok(())
    });
}

#[test]
fn an_agent_signs_in_with_the_key_of_agents_and_both_keys_are_rotated_together() {
    run(async {
        let f = Field::prepare(&[("h", "human"), ("p", "pair"), ("a", "ai")]).await?;
        let mcp = || json!({ "client": "mcp" });
        for slug in ["h", "p", "a"] {
            let refused = refusal(f.sign_in(f.person(slug), mcp()).await);
            assert_eq!(refused.0, (403, "agent_key_required".into()));
        }
        f.sign_in(f.agent("p"), mcp()).await?;
        for (key, division, actor) in [
            (f.person("h"), "human", "human"),
            (f.person("p"), "pair", "human"),
            (f.agent("p"), "pair", "agent"),
            (f.person("a"), "ai", "human"),
            (f.agent("a"), "ai", "agent"),
        ] {
            let view = f.division(key).await?;
            assert_eq!(
                (&view["division"], &view["actor"]),
                (&json!(division), &json!(actor))
            );
        }
        // The key itself is a bearer for the exchange only.
        let direct = request("GET", "/portal/me", f.agent("p"), None);
        assert_eq!(refusal(f.stage.host.participant(direct).await).0.0, 401);

        let old = [f.person("p"), f.agent("p")];
        let mut sessions = Vec::new();
        for key in old {
            sessions.push(f.sign_in(key, json!({})).await?);
        }
        let rotate = |slug: &str| {
            let team = &f.seats[slug].team_id;
            format!("/events/{}/teams/{team}/rotate-login-key", f.event)
        };
        let rotated = f.stage.admin("POST", &rotate("p"), Value::Null).await?.body;
        for session in sessions {
            let read = request("GET", "/portal/me", &session, None);
            assert_eq!(refusal(f.stage.host.participant(read).await).0.0, 401);
        }
        for key in old {
            assert_eq!(refusal(f.sign_in(key, json!({})).await).0.0, 401);
        }
        let fresh = rotated["agentKey"].as_str().unwrap();
        assert_eq!(f.division(fresh).await?["actor"], "agent");
        let rotated = f.stage.admin("POST", &rotate("h"), Value::Null).await?.body;
        assert!(rotated.get("agentKey").is_none());
        Ok(())
    });
}

#[test]
fn the_one_instruction_is_taken_once_before_the_start_and_survives_a_restart() {
    run(async {
        let mut f = Field::prepare(&[("a", "ai"), ("late", "ai"), ("h", "human")]).await?;
        let send = |text: Value| json!({ "text": text });
        for text in [
            json!(""),
            json!(" \n "),
            json!(5),
            json!("nul\0"),
            json!("x".repeat(8001)),
        ] {
            let refused = f
                .refused(f.person("a"), "POST", INSTRUCTION, send(text))
                .await;
            assert_eq!(refused, (400, "invalid_instruction".into()));
        }
        let own = f.division(f.person("a")).await?;
        assert_eq!(own["instruction"], json!({ "open": true }));
        let body = Some(send(json!("first\r\nline two")));
        f.call(f.person("a"), "POST", INSTRUCTION, body).await?;
        let human = f
            .refused(f.person("h"), "POST", INSTRUCTION, send(json!("x")))
            .await;
        assert_eq!(human.0, 404);

        f.stage = f.stage.restart().await?;
        let again = f
            .refused(f.person("a"), "POST", INSTRUCTION, send(json!("second")))
            .await;
        assert_eq!(again, (409, "instruction_already_sent".into()));
        let own = f.division(f.person("a")).await?;
        assert_eq!(own["instruction"]["text"], "first\nline two");
        // Until the start the agent learns only that there is one.
        let waiting = f.division(f.agent("a")).await?["instruction"].clone();
        assert!(waiting["sentAt"].is_string() && waiting.get("text").is_none());

        let start = f.stage.platform.now.get() + MINUTE;
        f.schedule(json!({ "startsAt": iso(start) })).await?;
        let late = f.division(f.person("late")).await?;
        assert_eq!(late["instruction"]["open"], true);
        f.stage.advance(MINUTE);
        let late = f
            .refused(f.person("late"), "POST", INSTRUCTION, send(json!("x")))
            .await;
        assert_eq!(late, (409, "instruction_closed".into()));
        let agent = f
            .refused(f.agent("late"), "POST", INSTRUCTION, send(json!("x")))
            .await;
        assert_eq!(agent, (403, "division_forbidden".into()));
        let read = f.division(f.agent("a")).await?;
        assert_eq!(read["instruction"]["text"], "first\nline two");
        let path = format!("/events/{}", f.event);
        let detail = f.stage.admin("GET", &path, Value::Null).await?.body;
        assert!(detail["teams"][0]["instructionSentAt"].is_string());
        assert!(!detail.to_string().contains("line two"));
        Ok(())
    });
}

#[test]
fn an_outage_a_short_recovery_and_a_gap_are_no_recovery() {
    run(async {
        let mut f = Field::prepare(&[("h", "human"), ("p", "pair")]).await?;
        f.stage.begin(&f.event).await?;
        assert_eq!(f.verdict("h").await?, "insufficient");
        let endpoint = format!("/portal/me/problems/{ID}/endpoints/frontend");
        for url in [&f.servers("p")[0].1, &f.servers("h")[1].1] {
            let refused = f
                .refused(f.person("h"), "POST", &endpoint, json!({ "url": url }))
                .await;
            assert_eq!(refused, (422, "not_own_server".into()));
        }
        f.register("h", f.person("h")).await?;
        // A server that never answered is not observed, exactly as for scoring.
        f.stage.simulator.probe_status.set(503);
        f.observe(1).await?;
        assert_eq!(f.verdict("h").await?, "insufficient");
        f.stage.simulator.probe_status.set(200);
        f.observe(2).await?;
        f.stage.simulator.probe_status.set(503);
        f.observe(6).await?;
        assert_eq!(f.verdict("h").await?, "down");
        f.stage.simulator.probe_status.set(200);
        f.observe(4).await?;
        assert_eq!(f.verdict("h").await?, "unstable");
        // The host did not run for a minute.
        f.stage.advance(MINUTE);
        f.observe(4).await?;
        assert_eq!(f.verdict("h").await?, "insufficient");
        f.observe(1).await?;
        let judged = f.judged("h").await?;
        assert_eq!(
            (&judged["verdict"], &judged["healthyMinutes"]),
            (&json!("recovered"), &json!(5))
        );
        assert_eq!(judged["observations"].as_array().unwrap().len(), 5);

        f.stage = f.stage.restart().await?;
        assert_eq!(f.judged("h").await?, judged);
        // The team reads the verdict without the host's records of it.
        let own = f.division(f.person("h")).await?;
        assert_eq!(own["recovery"][0]["verdict"], "recovered");
        assert!(!own.to_string().contains("generation"));
        assert_eq!(f.verdict("p").await?, "insufficient");

        // A redeployment starts over.
        let job = f.job("h");
        f.stage.store.put_job(&Job {
            deployed_at: Some(f.stage.platform.now.get()),
            ..job
        })?;
        f.observe(2).await?;
        let judged = f.judged("h").await?;
        assert_eq!(
            (&judged["verdict"], &judged["healthyMinutes"]),
            (&json!("unstable"), &json!(2))
        );

        // The teardown that ends an event keeps its last verdict.
        f.observe(5).await?;
        let judged = f.judged("h").await?;
        assert_eq!(judged["verdict"], "recovered");
        f.stage.remove(&f.event).await?;
        f.stage.advance(90 * MINUTE);
        assert_eq!(f.judged("h").await?, judged);
        Ok(())
    });
}

#[test]
fn every_division_has_a_ranking_of_its_own() {
    run(async {
        let teams = [("h1", "human"), ("h2", "human"), ("p", "pair"), ("a", "ai")];
        let f = Field::prepare(&teams).await?;
        f.schedule(json!({ "startNow": true, "durationMinutes": 20 }))
            .await?;
        f.register("p", f.agent("p")).await?;
        f.observe(3).await?;
        f.register("h2", f.person("h2")).await?;
        f.observe(2).await?;
        let rows = |entries: &Value| -> Vec<(String, i64)> {
            let entries = entries.as_array().unwrap().iter();
            let row = |entry: &Value| {
                let name = entry["teamName"].as_str().unwrap().to_owned();
                (name, entry["score"].as_f64().unwrap() as i64)
            };
            entries.map(row).collect()
        };
        let board = f
            .call(f.person("h1"), "GET", "/portal/leaderboard", None)
            .await?;
        assert_eq!(board["division"], "human");
        assert_eq!(
            rows(&board["entries"]),
            [("h2".into(), 200), ("h1".into(), 0)]
        );
        let others = board["otherDivisions"].as_array().unwrap();
        let named = |index: usize| (&others[index]["division"], rows(&others[index]["entries"]));
        assert_eq!(named(0), (&json!("pair"), vec![("p".into(), 500)]));
        assert_eq!(named(1), (&json!("ai"), vec![("a".into(), 0)]));

        let path = "/portal/leaderboard/score-events";
        let timeline = f.call(f.person("p"), "GET", path, None).await?;
        assert_eq!(timeline["teams"].as_array().unwrap().len(), 1);
        let human = &timeline["otherDivisions"][0];
        assert_eq!(human["division"], "human");
        assert_eq!(human["teams"].as_array().unwrap().len(), 2);

        f.schedule(json!({ "scoreboardFreezeMinutes": 17 })).await?;
        let frozen = f
            .call(f.person("h1"), "GET", "/portal/leaderboard", None)
            .await?;
        assert_eq!(frozen["scoreboardFrozen"], true);
        assert!(
            rows(&frozen["entries"])
                .iter()
                .all(|(_, score)| *score == 0)
        );
        assert_eq!(
            rows(&frozen["otherDivisions"][0]["entries"]),
            [("p".into(), 300)]
        );
        Ok(())
    });
}
