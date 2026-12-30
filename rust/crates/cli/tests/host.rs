//! The host's own two listeners: roles, sessions, origins, limits and restarts.

mod support;

use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};
use support::{PROBLEM, UNKNOWN_KEY, call, run};
use tenkacloud_core::store::HostStore;
use tenkacloud_sqlite::LocalDatabase;

#[test]
fn public_configuration_has_no_credentials_and_nobody_is_signed_in_automatically() {
    run(async |f| {
        let event = f.create().await?;
        for origin in [&f.host.admin_origin, &f.host.participant_origin] {
            let config = call(origin, "GET", "/runtime-config.json", &[], "").await?;
            assert_eq!(config.status, 200);
            assert_eq!(config.json()["localPlay"], true);
            assert!(!config.text().contains(&f.host.master_key));
            assert!(
                event
                    .teams
                    .iter()
                    .all(|team| !config.text().contains(&team.key))
            );
        }
        let (admin, participant) = (&f.host.admin_origin, &f.host.participant_origin);
        assert_eq!(
            call(admin, "GET", "/api/events", &[], "").await?.status,
            401
        );
        assert_eq!(
            call(participant, "GET", "/api/portal/me", &[], "")
                .await?
                .status,
            401
        );
        let wrong = json!({ "key": UNKNOWN_KEY });
        assert_eq!(
            f.bearer(admin, "POST", "/api/host/login", "", wrong)
                .await?
                .status,
            401
        );
        Ok(())
    });
}

#[test]
fn each_listener_refuses_the_other_role() {
    run(async |f| {
        let event = f.create().await?;
        let organizer = f.session["idToken"].as_str().unwrap_or("").to_owned();
        let (admin, participant) = (&f.host.admin_origin, &f.host.participant_origin);
        let team = f
            .bearer(
                admin,
                "GET",
                "/api/events",
                &event.teams[0].key,
                Value::Null,
            )
            .await?;
        assert_eq!(team.status, 401);
        for (path, status) in [("/api/events", 404), ("/api/portal/me", 401)] {
            let answer = f
                .bearer(participant, "GET", path, &organizer, Value::Null)
                .await?;
            assert_eq!(answer.status, status, "{path}");
        }
        let key = json!({ "key": f.organizer_key });
        let login = f
            .bearer(participant, "POST", "/api/host/login", "", key)
            .await?;
        assert_eq!(login.status, 404);
        Ok(())
    });
}

#[test]
fn foreign_hosts_origins_and_sites_are_refused() {
    run(async |f| {
        let admin = &f.host.admin_origin;
        let evil = [("origin", "https://evil.example")];
        assert_eq!(
            call(admin, "GET", "/api/events", &evil, "").await?.status,
            403
        );
        let host = [("host", "evil.example")];
        assert_eq!(
            call(admin, "GET", "/api/events", &host, "").await?.status,
            403
        );
        let followed = |destination| {
            [
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", destination),
            ]
        };
        for (origin, api) in [
            (admin, "/api/events"),
            (&f.host.participant_origin, "/api/portal/me"),
        ] {
            let link = followed("document");
            assert_eq!(call(origin, "GET", "/login", &link, "").await?.status, 200);
            assert_eq!(call(origin, "GET", api, &link, "").await?.status, 403);
            let framed = call(origin, "GET", "/login", &followed("iframe"), "").await?;
            assert_eq!(framed.status, 403);
            let scripted = [
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "cors"),
                ("sec-fetch-dest", "empty"),
            ];
            let config = call(origin, "GET", "/runtime-config.json", &scripted, "").await?;
            assert_eq!(config.status, 403);
        }
        Ok(())
    });
}

#[test]
fn private_files_and_malformed_or_oversized_bodies_are_refused() {
    run(async |f| {
        let admin = &f.host.admin_origin;
        for path in [
            "/host-key.json",
            "/hosting.sqlite",
            "/assets/%2e%2e/hosting.sqlite",
        ] {
            let answer = call(admin, "GET", path, &[], "").await?;
            assert_eq!(answer.status, 404, "{path}");
            assert!(!answer.text().contains(&f.host.master_key));
        }
        let script = call(admin, "GET", "/assets/app.js", &[], "").await?;
        assert_eq!((script.status, script.text().as_str()), (200, "export {}"));
        let headers = [("content-type", "application/json")];
        assert_eq!(
            call(admin, "POST", "/api/host/login", &headers, "{")
                .await?
                .status,
            400
        );
        let large = json!({ "key": "x".repeat(70_000) }).to_string();
        assert_eq!(
            call(admin, "POST", "/api/host/login", &headers, large)
                .await?
                .status,
            413
        );
        Ok(())
    });
}

#[test]
fn concurrent_submissions_award_a_flag_once_and_only_to_its_own_team() {
    run(async |f| {
        let event = f.event().await?;
        let [a, b] = &event.teams[..] else {
            panic!("two teams")
        };
        let (own, other) = (f.open_exercise(a).await?, f.open_exercise(b).await?);
        assert_ne!(own.flag, other.flag);
        assert_ne!(own.origin, other.origin);
        let submissions = (0..12).map(|_| f.submit(a, &own.flag));
        let mut accepted = 0;
        for answer in futures_util::future::join_all(submissions).await {
            let answer = answer?;
            assert_eq!(answer.status, 200, "{}", answer.text());
            accepted += usize::from(answer.json()["kind"] == "ok");
        }
        assert_eq!(accepted, 1);
        assert_eq!(f.store().team(&a.id)?.score.0, 100.0);
        assert_eq!(f.store().team(&a.id)?.score_events.len(), 1);
        assert_eq!(f.submit(b, &own.flag).await?.json()["kind"], "wrong");
        assert_eq!(f.store().team(&b.id)?.score.0, -5.0);
        let forged = json!({ "problemId": PROBLEM, "flag": other.flag, "teamId": a.id });
        let forged = f
            .play(b, "POST", "/api/portal/me/submit-flag", forged)
            .await?;
        assert_eq!(forged.status, 400);
        Ok(())
    });
}

#[test]
fn only_the_scoring_request_may_exceed_the_ordinary_body_limit() {
    run(async |f| {
        let event = f.event().await?;
        let team = &event.teams[0];
        let sealed = f.submit(team, &"x".repeat(80_000)).await?;
        assert_eq!(
            (sealed.status, &sealed.json()["kind"]),
            (200, &json!("wrong"))
        );
        for oversized in ["x".repeat(128 * 1024), "あ".repeat(45_000)] {
            assert_eq!(f.submit(team, &oversized).await?.status, 413);
        }
        // Oversized requests never reach scoring.
        assert_eq!(f.store().team(&team.id)?.score.0, -5.0);
        let name = json!({ "teamName": "x".repeat(70_000) });
        assert_eq!(
            f.play(team, "PATCH", "/api/portal/me", name).await?.status,
            413
        );
        Ok(())
    });
}

#[test]
fn a_restart_keeps_teams_credentials_scores_receipts_and_runtimes() {
    run(async |f| {
        let event = f.event().await?;
        let team = event.teams[0].clone();
        let opened = f.open_exercise(&team).await?;
        let body = json!({ "problemId": PROBLEM, "flag": opened.flag }).to_string();
        for restarted in [false, true] {
            if restarted {
                f.restart().await?;
            }
            let bearer = format!("Bearer {}", f.sign_in(&team.key).await?);
            let headers = [
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
                ("idempotency-key", "durable-request-1"),
            ];
            let path = "/api/portal/me/submit-flag";
            let answer = call(
                &f.host.participant_origin,
                "POST",
                path,
                &headers,
                body.as_str(),
            )
            .await?;
            assert_eq!(answer.json()["kind"], "ok", "{}", answer.text());
            assert_eq!(f.store().team(&team.id)?.score_events.len(), 1);
        }
        assert_eq!(f.exercises.starts.borrow().len(), 2);
        assert_eq!(
            f.host.organizer_key, None,
            "The key is shown only when it is first made."
        );
        assert_eq!(f.open_exercise(&team).await?.flag, opened.flag);
        assert_eq!(
            f.admin("GET", "/api/events", Value::Null).await?.status,
            200
        );
        Ok(())
    });
}

#[test]
fn sessions_can_be_revoked_expire_and_guessing_is_limited() {
    run(async |f| {
        let admin = f.host.admin_origin.clone();
        let form = [("content-type", "application/x-www-form-urlencoded")];
        let refresh = f.session["refreshToken"].as_str().unwrap_or("").to_owned();
        let revoked = call(
            &admin,
            "POST",
            "/api/host/oauth2/revoke",
            &form,
            format!("token={refresh}"),
        );
        assert_eq!(revoked.await?.status, 200);
        assert_eq!(
            f.admin("GET", "/api/events", Value::Null).await?.status,
            401
        );
        f.login().await?;
        // Organizer-key sessions have no idle limit; only the eight-hour deadline ends them.
        f.advance(15 * 60_000 + 1);
        assert_eq!(
            f.admin("GET", "/api/events", Value::Null).await?.status,
            200
        );
        f.advance(8 * 60 * 60_000);
        assert_eq!(
            f.admin("GET", "/api/events", Value::Null).await?.status,
            401
        );
        f.advance(60_001);
        for attempt in 0..11 {
            let wrong = json!({ "key": UNKNOWN_KEY });
            let answer = f
                .bearer(&admin, "POST", "/api/host/login", "", wrong)
                .await?;
            assert_eq!(answer.status, if attempt < 10 { 401 } else { 429 });
        }
        Ok(())
    });
}

#[test]
fn state_is_private_and_has_one_writer() {
    run(async |f| {
        let database = f.data().join("hosting.sqlite");
        let second = LocalDatabase::open(&database)?;
        let refused = HostStore::open(std::rc::Rc::new(second));
        assert!(refused.is_err_and(|error| error.to_string().contains("lock")));
        for (path, mode) in [
            (database, 0o600),
            (f.data(), 0o700),
            (f.data().join("host-key"), 0o600),
        ] {
            let stat = std::fs::metadata(&path).unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(
                stat.permissions().mode() & 0o777,
                mode,
                "{}",
                path.display()
            );
        }
        Ok(())
    });
}

#[test]
fn startup_codes_expire_are_consumed_once_and_share_the_key_limit() {
    run(async |f| {
        let admin = &f.host.admin_origin;
        let login = |body| f.bearer(admin, "POST", "/api/host/login", "", body);
        let code = json!({"code": f.host.startup_code()?});
        assert_eq!(login(code.clone()).await?.status, 200);
        assert_eq!(login(code).await?.status, 401);
        let stale = json!({"code": f.host.startup_code()?});
        f.advance(600_000);
        assert_eq!(login(stale).await?.status, 401);
        f.advance(60_001);
        for _ in 0..10 {
            assert_eq!(login(json!({"code":UNKNOWN_KEY})).await?.status, 401);
        }
        assert_eq!(login(json!({"key": UNKNOWN_KEY})).await?.status, 429);
        Ok(())
    });
}
