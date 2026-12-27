//! The competitors' AWS accounts an organizer registers.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use serde_json::{Value, json};
use support::simulator::{ACCOUNT, COMPETITOR, OPERATOR, REGION};
use support::{Stage, refusal, request, run};

const ACCOUNTS: &str = "/admin/competitor-accounts";
const OTHER: &str = "210987654321";

#[test]
fn only_an_account_the_host_can_use_is_registered() {
    run(async {
        let stage = Stage::amazon().await?;
        for (body, status) in [
            (json!({}), 400),
            (json!({ "awsAccountId": "12345" }), 422),
            (json!({ "awsAccountId": OPERATOR }), 422),
            (
                json!({ "awsAccountId": COMPETITOR, "region": "eu-west-1" }),
                422,
            ),
            (
                json!({ "awsAccountId": COMPETITOR, "competitorRoleName": "a b" }),
                422,
            ),
            (
                json!({ "awsAccountId": COMPETITOR, "alias": "x".repeat(121) }),
                400,
            ),
        ] {
            let refused = refusal(stage.admin("POST", ACCOUNTS, body.clone()).await);
            assert_eq!(refused.0.0, status, "{body}");
        }
        // A competitor's account stays one, whatever was said about it.
        let body = json!({
            "awsAccountId": COMPETITOR, "region": REGION, "alias": "Red", "hostingAccount": true,
        });
        let added = stage.admin("POST", ACCOUNTS, body.clone()).await?;
        assert_eq!(added.status, 201);
        assert!(added.body.get("hostingAccount").is_none());
        assert_eq!(added.body["verified"], false);
        assert_eq!(added.body["tenkaCloudAccountId"], OPERATOR);
        assert_eq!(refusal(stage.admin("POST", ACCOUNTS, body).await).0.0, 409);

        // A participant's session does nothing here, and neither does an unknown path.
        let outside = request("GET", ACCOUNTS, "nobody", None);
        assert_eq!(refusal(stage.host.admin(outside).await).0.0, 401);
        for (method, rest) in [
            ("GET", format!("/{COMPETITOR}")),
            ("POST", format!("/{COMPETITOR}/open")),
            ("DELETE", "/12".to_owned()),
            ("POST", format!("/{OTHER}/verify")),
        ] {
            let path = format!("{ACCOUNTS}{rest}");
            let refused = refusal(stage.admin(method, &path, Value::Null).await);
            assert_eq!(refused.0.0, 404, "{method} {rest}");
        }
        let foreign = format!("{ACCOUNTS}/{COMPETITOR}/verify?authorityId=a&generation=1");
        assert!(stage.admin("POST", &foreign, Value::Null).await.is_err());
        Ok(())
    });
}

#[test]
fn a_list_of_accounts_says_what_became_of_every_entry() {
    run(async {
        let stage = Stage::amazon().await?;
        let bulk = format!("{ACCOUNTS}/bulk");
        for body in [json!({}), json!({ "accounts": [] })] {
            assert_eq!(refusal(stage.admin("POST", &bulk, body).await).0.0, 400);
        }
        let crowd: Vec<Value> = (0..101).map(|_| json!({ "awsAccountId": OTHER })).collect();
        let crowd = stage.admin("POST", &bulk, json!({ "accounts": crowd }));
        assert_eq!(refusal(crowd.await).0.0, 400);
        let body = json!({
            "defaults": { "alias": "Finals" },
            "accounts": [
                { "awsAccountId": COMPETITOR },
                { "awsAccountId": COMPETITOR },
                { "awsAccountId": "12" },
                { "awsAccountId": OTHER, "alias": "Blue" },
                { "awsAccountId": OTHER, "simulatorAuthority": { "authorityId": "x" } },
                5,
            ],
        });
        let done = stage.admin("POST", &bulk, body).await?.body;
        let results = done["results"].as_array().unwrap();
        let outcomes: Vec<&Value> = results.iter().map(|each| &each["outcome"]).collect();
        let expected = [
            "created",
            "duplicate",
            "invalid",
            "created",
            "invalid",
            "invalid",
        ];
        assert_eq!(outcomes, expected);
        assert!(
            results[1]["message"]
                .as_str()
                .unwrap()
                .contains("already registered")
        );
        let counts = ["created", "duplicate", "invalid", "failed"].map(|key| done[key].clone());
        assert_eq!(counts, [json!(2), json!(1), json!(3), json!(0)]);
        let listed = stage.admin("GET", ACCOUNTS, Value::Null).await?.body;
        let aliases = listed["items"].as_array().unwrap().iter();
        let mut aliases: Vec<&str> = aliases
            .map(|each| each["alias"].as_str().unwrap())
            .collect();
        aliases.sort_unstable();
        assert_eq!(aliases, ["Blue", "Finals"]);
        Ok(())
    });
}

#[test]
fn an_account_stays_as_long_as_an_event_uses_it() {
    run(async {
        let stage = Stage::plain().await?;
        // The Simulator has one account, and an unverified one takes no team.
        let other = json!({ "awsAccountId": OTHER });
        assert_eq!(refusal(stage.admin("POST", ACCOUNTS, other).await).0.0, 422);
        let own = json!({ "awsAccountId": ACCOUNT });
        stage.admin("POST", ACCOUNTS, own).await?;
        let team = |account: Value| {
            json!({
                "name": "Match", "problems": [{ "problemId": "sample-parameter" }],
                "teams": [{ "internalSlug": "red", "awsAccountId": account }],
            })
        };
        for account in [Value::Null, json!(OTHER), json!(ACCOUNT)] {
            let refused = refusal(stage.admin("POST", "/events", team(account.clone())).await);
            assert!(matches!(refused.0.0, 409 | 422), "{account}: {refused:?}");
        }
        let path = format!("{ACCOUNTS}/{ACCOUNT}");
        let removed = stage.admin("DELETE", &path, Value::Null).await?.body;
        assert_eq!(removed, json!({ "deleted": true }));

        let (event, _) = stage.play(&["sample-parameter"], &["red"]).await?;
        assert_eq!(
            refusal(stage.admin("DELETE", &path, Value::Null).await).0.0,
            409
        );
        stage.remove(&event).await?;
        let listed = stage.admin("GET", ACCOUNTS, Value::Null).await?.body;
        assert_eq!(listed["items"].as_array().unwrap().len(), 1);
        Ok(())
    });
}
