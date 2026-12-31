//! End-to-end decisions at the shared entrance, using a real in-memory SQLite database.
mod support;
use serde_json::{Value, json};
use support::{FakeEngine, Host, refusal, request, run};
use tenkacloud_core::{api::ApiResponse, error::Result};
const ENTRY: &str = "/portal/entrance";
const ME: &str = "/portal/person";

async fn post(h: &Host, path: &str, token: &str, body: Value) -> Result<ApiResponse> {
    h.host
        .participant(request("POST", path, token, Some(body)))
        .await
}
async fn join(h: &Host, ticket: &Value, i: usize) -> Result<String> {
    let answer = post(
        h,
        ENTRY,
        "",
        json!({"ticket":ticket,"clientId":format!("{i:032}"),"name":format!("Guest {i}")}),
    )
    .await?;
    assert_eq!(answer.status, 200);
    Ok(answer.body["token"].as_str().expect("participant").into())
}
async fn host(h: &Host, path: &str, body: Value) -> Result<Value> {
    Ok(h.admin("POST", path, Some(body)).await?.body)
}
async fn me(h: &Host, token: &str) -> Result<Value> {
    Ok(h.host
        .participant(request("GET", ME, token, None))
        .await?
        .body)
}
#[test]
fn three_ways_to_seat_120_people_once() {
    run(async {
        for mode in ["choose", "roster", "draw"] {
            let h = Host::start(FakeEngine::with(&["alpha"])).await?;
            let names = (0..40).map(|i| format!("t-{i}")).collect::<Vec<_>>();
            let ids = names.iter().map(String::as_str).collect::<Vec<_>>();
            let (event, teams) = h.create(&["alpha"], &ids).await?;
            let path = format!("/events/{event}/entrance");
            let roster = (0..120)
                .map(|i| format!("Guest {i}\t組{}", i % 40))
                .collect::<Vec<_>>()
                .join("\n");
            let room = host(
                &h,
                &path,
                json!({"action":"open","mode":mode,"roster":roster}),
            )
            .await?;
            let start = std::time::Instant::now();
            for i in 0..120 {
                let session = join(&h, &room["link"], i).await?;
                if mode == "choose" {
                    post(
                        &h,
                        ME,
                        &session,
                        json!({"action":"choose","team":teams[i%40].team_id}),
                    )
                    .await?;
                }
                if i == 0 {
                    join(&h, &room["code"], i).await?;
                }
            }
            if mode == "draw" {
                host(&h, &path, json!({"action":"draw","size":3})).await?;
            }
            let summary = h.admin("GET", &path, None).await?.body;
            assert_eq!(summary["people"].as_array().expect("people").len(), 120);
            assert_eq!(summary["teams"].as_array().expect("teams").len(), 40);
            for team in summary["teams"].as_array().expect("teams") {
                assert_eq!(team["count"], 3);
            }
            eprintln!("{mode}: {:?}", start.elapsed());
            assert!(start.elapsed().as_secs() < 60);
        }
        Ok(())
    })
}

#[test]
fn a_transfer_is_one_person_and_showing_them_out_leaves_the_team_in() {
    run(async {
        let h = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = h.create(&["alpha"], &["red", "blue"]).await?;
        let path = format!("/events/{event}/entrance");
        let room = host(&h, &path, json!({"action":"open","mode":"choose"})).await?;
        let one = join(&h, &room["code"], 1).await?;
        let two = join(&h, &room["link"], 2).await?;
        let choose = |i: usize| json!({"action":"choose","team":teams[i].team_id});
        post(&h, ME, &one, choose(1)).await?;
        for who in [&one, &two] {
            post(&h, ME, who, choose(0)).await?;
        }
        let hand = post(&h, ME, &one, json!({"action":"transfer"})).await?.body["transfer"].clone();
        let desktop = join(&h, &hand["link"], 3).await?;
        assert_eq!(me(&h, &desktop).await?["peers"], json!(["Guest 2"]));
        assert_eq!(
            post(&h, ENTRY, "", json!({"ticket":hand["code"]}))
                .await?
                .status,
            422
        );
        let again =
            post(&h, ME, &one, json!({"action":"transfer"})).await?.body["transfer"].clone();
        h.advance(600000);
        assert_eq!(
            post(&h, ENTRY, "", json!({"ticket":again["code"]}))
                .await?
                .status,
            422
        );
        assert_eq!(
            post(&h, ENTRY, "", json!({"ticket":again["link"]}))
                .await?
                .status,
            422
        );
        h.deploy(&event).await?;
        assert!(
            h.admin(
                "PATCH",
                &format!("/events/{event}/schedule"),
                Some(json!({"startNow":true}))
            )
            .await
            .is_err()
        );
        assert!(
            h.admin("POST", &path, Some(json!({"action":"start"})))
                .await
                .is_err()
        );
        let live = host(&h, &path, json!({"action":"start","confirmEmpty":true})).await?;
        assert_eq!(live["people"].as_array().expect("people").len(), 2);
        assert!(post(&h, ME, &one, choose(1)).await.is_err());
        let late = join(&h, &room["link"], 5).await?;
        assert_eq!(me(&h, &late).await?["waiting"], "late");
        let all = host(&h, &path, json!({"action":"close"})).await?;
        assert_eq!(
            post(&h, ENTRY, "", json!({"ticket":room["link"]}))
                .await?
                .status,
            422
        );
        assert!(
            h.admin(
                "POST",
                &path,
                Some(json!({"action":"open","mode":"choose"}))
            )
            .await
            .is_err()
        );
        let fresh = host(&h, &path, json!({"action":"replace"})).await?;
        assert_ne!(fresh["link"], room["link"]);
        assert_eq!(
            post(&h, ENTRY, "", json!({"ticket":room["code"]}))
                .await?
                .status,
            422
        );
        host(
            &h,
            &path,
            json!({"action":"move","person":all["people"][2]["id"],"team":teams[0].team_id}),
        )
        .await?;
        assert_eq!(me(&h, &late).await?["team"], "red");
        host(
            &h,
            &path,
            json!({"action":"remove","person":all["people"][0]["id"]}),
        )
        .await?;
        assert_eq!(
            refusal(
                h.host
                    .participant(request("GET", "/portal/me", &one, None))
                    .await
            )
            .0,
            401
        );
        assert!(me(&h, &desktop).await.is_err());
        assert_eq!(me(&h, &two).await?["team"], "red");
        h.host
            .participant(request("GET", "/portal/me", &two, None))
            .await?;
        h.admin("DELETE", &format!("/events/{event}"), None).await?;
        assert!(me(&h, &two).await.is_err());
        Ok(())
    })
}

#[test]
fn unknown_and_duplicate_names_wait_privately_and_an_organizer_can_fix_them() {
    run(async {
        let h = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = h.create(&["alpha"], &["red", "blue"]).await?;
        h.deploy(&event).await?;
        let path = format!("/events/{event}/entrance");
        let room = host(
            &h,
            &path,
            json!({"action":"open","mode":"roster","roster":"Guest 1\t東京\nNot present\t大阪"}),
        )
        .await?;
        let known = join(&h, &room["link"], 1).await?;
        let unknown = join(&h, &room["link"], 2).await?;
        let data = json!({"ticket":room["link"],"clientId":"x".repeat(48),"name":"Guest 1"});
        let second = post(&h, ENTRY, "", data).await?.body;
        let second = second["token"].as_str().expect("person");
        let projected = h
            .admin("GET", &format!("{path}?present=true"), None)
            .await?
            .body;
        assert_eq!(projected["total"], 3);
        assert_eq!(projected["people"], json!([]));
        assert_eq!(projected["teams"], json!([]));
        for private in [
            "Guest",
            "Not present",
            "東京",
            "大阪",
            "teamLoginKey",
            "agentKey",
        ] {
            assert!(!projected.to_string().contains(private));
        }
        assert_eq!(me(&h, &known).await?["team"], "東京");
        assert!(!me(&h, &known).await?.to_string().contains("Not present"));
        assert_eq!(me(&h, &unknown).await?["waiting"], "unknown");
        assert_eq!(me(&h, second).await?["waiting"], "claimed");
        let state = h.admin("GET", &path, None).await?.body;
        for i in [1, 2] {
            host(
                &h,
                &path,
                json!({"action":"move","person":state["people"][i]["id"],"team":teams[1].team_id}),
            )
            .await?;
        }
        host(&h, &path, json!({"action":"start"})).await?;
        host(
            &h,
            &path,
            json!({"action":"move","person":state["people"][0]["id"],"team":teams[1].team_id}),
        )
        .await?;
        assert_eq!(me(&h, &known).await?["team"], "大阪");
        assert!(h.platform.log.borrow().iter().all(|s| !s.contains("Guest")));
        Ok(())
    })
}
#[test]
fn codes_share_one_failure_budget_and_only_the_first_device_redeems_a_transfer() {
    run(async {
        let h = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, _) = h.create(&["alpha"], &["red", "blue"]).await?;
        let path = format!("/events/{event}/entrance");
        let room = host(&h, &path, json!({"action":"open","mode":"draw"})).await?;
        for _ in 0..200 {
            assert_eq!(
                post(&h, ENTRY, "", json!({"ticket":"00000000"}))
                    .await?
                    .status,
                422
            );
        }
        let first = join(&h, &room["code"], 0).await?;
        for _ in 0..40 {
            assert_eq!(
                post(&h, ENTRY, "", json!({"ticket":"00000000"}))
                    .await?
                    .status,
                422
            );
        }
        assert_eq!(
            refusal(post(&h, ENTRY, "", json!({"ticket":room["code"]})).await).0,
            429
        );
        h.advance(300000);
        let second = join(&h, &room["code"], 1).await?;
        let people = host(&h, &path, json!({"action":"draw","count":3})).await?;
        assert_eq!(people["teams"].as_array().expect("teams").len(), 3);
        host(&h, &path, json!({"action":"draw","size":2})).await?;
        assert_eq!(
            me(&h, &first).await?["team"],
            me(&h, &second).await?["team"]
        );
        let pass = host(
            &h,
            &path,
            json!({"action":"transfer","person":people["people"][0]["id"]}),
        )
        .await?;
        let pass = &pass["transfer"];
        let desktop = join(&h, &pass["code"], 3).await?;
        assert_eq!(me(&h, &desktop).await?, me(&h, &first).await?);
        assert_eq!(
            post(&h, ENTRY, "", json!({"ticket":pass["link"]}))
                .await?
                .status,
            422
        );
        Ok(())
    })
}

#[test]
fn returning_to_a_seat_checks_revocation_after_twelve_hours() {
    run(async {
        let mut h = Host::start(FakeEngine::with(&["alpha"])).await?;
        let (event, teams) = h.create(&["alpha"], &["red", "blue"]).await?;
        let path = format!("/events/{event}/entrance");
        let room = host(&h, &path, json!({"action":"open","mode":"choose"})).await?;
        let mut input = json!({"ticket":room["code"],"clientId":"a".repeat(32),"name":""});
        assert_eq!(
            post(&h, ENTRY, "", input.clone()).await?.body,
            json!({"needsName":true})
        );
        input["name"] = json!("Guest");
        let entered = post(&h, ENTRY, "", input).await?.body;
        let token = entered["token"].as_str().expect("issued");
        let remember = entered["remember"].as_str().expect("return");
        post(
            &h,
            ME,
            token,
            json!({"action":"choose","team":teams[0].team_id}),
        )
        .await?;
        assert_eq!(
            refusal(h.host.participant(request("GET", ME, remember, None)).await).0,
            401
        );
        h.advance(12 * 60 * 60 * 1000);
        assert_eq!(
            refusal(h.host.participant(request("GET", ME, token, None)).await).0,
            401
        );
        let next = post(&h, ME, remember, json!({"action":"resume"}))
            .await?
            .body;
        let current = next["token"].as_str().expect("renewed");
        assert_eq!(me(&h, current).await?["team"], "red");
        // The organizer's shorter session has also expired.
        let key = h.host.rotate_organizer_key()?;
        let signed = h
            .host
            .admin(request("POST", "/host/login", "", Some(json!({"key":key}))))
            .await?;
        h.organizer = signed.body["accessToken"]
            .as_str()
            .expect("organizer")
            .to_owned();
        let all = host(&h, &path, json!({"action":"close"})).await?;
        host(
            &h,
            &path,
            json!({"action":"remove","person":all["people"][0]["id"]}),
        )
        .await?;
        assert_eq!(
            refusal(post(&h, ME, remember, json!({"action":"resume"})).await).0,
            401
        );
        assert_eq!(
            refusal(h.host.participant(request("GET", ME, current, None)).await).0,
            401
        );
        Ok(())
    })
}

#[test]
fn growing_roster_keeps_distinct_simulators_with_the_same_account() {
    use std::rc::Rc;
    use tenkacloud_core::{
        domain::HostSettings,
        engine::AccountConnection,
        model::{SimulatorAuthority, authority_unavailable},
    };
    use tenkacloud_sqlite::LocalDatabase;
    struct Connections;
    #[async_trait::async_trait(?Send)]
    impl AccountConnection for Connections {
        fn selects_authority(&self) -> bool {
            true
        }
        fn select_authority(
            &self,
            binding: &SimulatorAuthority,
        ) -> Result<Rc<dyn AccountConnection>> {
            if binding.generation != 1 {
                return Err(authority_unavailable());
            }
            Ok(Rc::new(Self))
        }
        fn region(&self) -> &str {
            "us-east-1"
        }
        fn operator_account_id(&self) -> &str {
            "111111111111"
        }
        fn external_id(&self) -> &str {
            "fixture"
        }
        async fn verify(&self, _: &str, _: &str) -> Result<()> {
            panic!("no external verification")
        }
    }
    run(async {
        let engine = FakeEngine::with(&[]);
        let problem = serde_json::from_value(
            json!({"problemId":"sample","name":"Sample","runtime":"cloudformation",
            "definition":json!({"kind":"cloudformation","metadata":{},"scoreFloor":0,"problem":{"scoring":{"kind":"verify"}}}).to_string()}),
        )?;
        engine.problems.replace(Rc::new(vec![problem]));
        let settings = HostSettings {
            account_connection: Some(Rc::new(Connections)),
            ..HostSettings::new(support::MASTER_KEY)
        };
        let h = Host::serve_with_settings(
            engine.clone(),
            engine,
            Rc::new(LocalDatabase::memory()?),
            support::TestPlatform::start(),
            settings,
        )
        .await?;
        let authority = |id: &str| json!({"authorityId":id,"generation":if id=="old" {2}else{1}});
        for name in ["one", "two", "three", "old"] {
            h.store.put_account(&serde_json::from_value(json!({"awsAccountId":"000000000000","simulatorAuthority":authority(name),
                "region":"us-east-1","competitorRoleName":"Practice","verified":true,"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"}))?)?;
        }
        let teams=["one","two"].map(|name|json!({"internalSlug":name,"awsAccountId":"000000000000","simulatorAuthority":authority(name)}));
        let event = host(
            &h,
            "/events",
            json!({"name":"Practice","problems":[{"problemId":"sample"}],"teams":teams}),
        )
        .await?;
        let id = event["eventId"].as_str().expect("event");
        let path = format!("/events/{id}/entrance");
        let mut open =
            json!({"action":"open","mode":"roster","roster":"Alice,Red\nBob,Blue\nCharlie,Green"});
        assert_eq!(
            refusal(h.admin("POST", &path, Some(open.clone())).await).1,
            "confirm_accounts"
        );
        open["confirmAccounts"] = json!(true);
        host(&h, &path, open).await?;
        let teams = h.store.teams(id)?;
        assert_eq!(teams.len(), 3);
        let added = teams
            .iter()
            .find(|t| t.internal_slug == "group-3")
            .expect("added");
        let target = added.aws.as_ref().expect("bound");
        assert_eq!(
            serde_json::to_value(&target.simulator_authority)?,
            authority("three")
        );
        Ok(())
    })
}
