//! Databases that earlier releases of the local host left behind.

mod support;

use std::rc::Rc;

use serde_json::{Value, json};
use support::{FakeEngine, Host, TestPlatform, refusal, request, run};
use tenkacloud_core::db::{SqlDatabase, text};
use tenkacloud_core::error::Result;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::params;
use tenkacloud_core::store::HostStore;
use tenkacloud_sqlite::LocalDatabase;

/// What a version 3 kept of its organizers.
const ACCOUNTS: &str = "
    CREATE TABLE host_organizer_users(
      id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL, role TEXT NOT NULL,
      status TEXT NOT NULL, auth_version INTEGER NOT NULL,
      password_hash TEXT NOT NULL, created_at INTEGER NOT NULL
    ) STRICT;
    INSERT INTO host_organizer_users VALUES
      ('user-1','admin','Admin','active',1,'hash-1',1), ('user-2','other','Admin','active',1,'hash-2',1);
    CREATE TABLE host_organizer_identities(
      issuer TEXT NOT NULL, subject TEXT NOT NULL,
      user_id TEXT NOT NULL REFERENCES host_organizer_users(id),
      PRIMARY KEY(issuer,subject), UNIQUE(issuer,user_id)
    ) STRICT;
    INSERT INTO host_organizer_identities VALUES ('local','admin','user-1');
    CREATE TABLE host_settings(key TEXT PRIMARY KEY,value TEXT NOT NULL) STRICT;
    INSERT INTO host_settings VALUES ('bootstrap_completed','true');
";

/// All rows of a table, as one text for each.
fn rows(database: &LocalDatabase, table: &str) -> Result<Vec<String>> {
    let columns = database.query("SELECT name FROM pragma_table_info(?)", params![table])?;
    let columns = columns.iter().map(|column| text(column, 0));
    let columns = columns.collect::<Result<Vec<_>>>()?.join(",");
    let select = format!("SELECT json_array({columns}) FROM {table} ORDER BY rowid");
    let rows = database.query(&select, &[])?;
    rows.iter()
        .map(|row| Ok(text(row, 0)?.to_owned()))
        .collect()
}

/// A database of that version with one event and the sessions of its time.
fn left_by(version: i64, more: &str) -> Result<Rc<LocalDatabase>> {
    let database = Rc::new(LocalDatabase::memory()?);
    database.exec(&format!(
        r#"CREATE TABLE host_schema(version INTEGER NOT NULL) STRICT;
        INSERT INTO host_schema VALUES ({version});
        CREATE TABLE host_events(id TEXT PRIMARY KEY,body TEXT NOT NULL) STRICT;
        INSERT INTO host_events VALUES ('event-1','{{"eventId":"event-1","name":"preserved"}}');
        CREATE TABLE host_sessions(token_hash TEXT PRIMARY KEY,refresh_hash TEXT NOT NULL,expires INTEGER NOT NULL) STRICT;
        INSERT INTO host_sessions VALUES ('old-token','old-refresh',100);
        {more}"#
    ))?;
    Ok(database)
}

fn opened(database: &Rc<LocalDatabase>) -> Result<HostStore> {
    HostStore::open(Rc::clone(database) as Rc<dyn SqlDatabase>)
}

#[test]
fn an_older_database_keeps_its_records_and_ends_its_sessions() -> Result<()> {
    let accounts = r#"
        CREATE TABLE host_accounts(account_id TEXT PRIMARY KEY,body TEXT NOT NULL) STRICT;
        INSERT INTO host_accounts VALUES ('account-1','{"accountId":"account-1"}');"#;
    let organizers = format!("{accounts}{ACCOUNTS}");
    for (version, more) in [(1, ""), (2, accounts), (3, &organizers)] {
        let database = left_by(version, more)?;
        let kept = |table| rows(&database, table);
        let (events, users) = (kept("host_events")?, kept("host_organizer_users"));
        // Whoever opens it again finds everything as the first one left it.
        for _ in 0..2 {
            opened(&database)?;
            assert_eq!(kept("host_schema")?, ["[5]"], "{version}");
            assert_eq!(kept("host_events")?, events);
            assert_eq!(kept("host_sessions")?, [] as [&str; 0]);
            assert_eq!(kept("host_accounts")?.len(), usize::from(version > 1));
        }
        if version == 3 {
            assert_eq!(kept("host_organizer_users")?, users?);
            assert_eq!(
                kept("host_settings")?,
                [r#"["bootstrap_completed","true"]"#]
            );
            let identities = kept("host_organizer_identities")?;
            let identity: Value = serde_json::from_str(&identities[0])?;
            let stable = json!(["local-password", "local-host", "admin", "user-1"]);
            assert_eq!(
                identity.as_array().map(|it| &it[1..]),
                stable.as_array().map(|it| &it[..])
            );
            assert_eq!(identities.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn a_database_that_cannot_be_brought_up_to_date_stays_as_it_was() -> Result<()> {
    // Two identities that would become the same one.
    let clash = "INSERT INTO host_organizer_identities VALUES ('local-host','admin','user-2');";
    let database = left_by(3, &format!("{ACCOUNTS}{clash}"))?;
    assert!(opened(&database).is_err());
    assert_eq!(rows(&database, "host_schema")?, ["[3]"]);
    assert_eq!(rows(&database, "host_sessions")?.len(), 1);
    assert_eq!(rows(&database, "host_organizer_identities")?.len(), 2);
    // One of a later release is not touched.
    let database = left_by(6, "")?;
    assert!(opened(&database).is_err());
    assert_eq!(rows(&database, "host_schema")?, ["[6]"]);
    assert_eq!(rows(&database, "host_sessions")?.len(), 1);
    Ok(())
}

#[test]
fn a_message_that_was_cut_in_the_middle_of_a_character_keeps_nobody_out() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        let platform = TestPlatform::start();
        let runtime = Rc::clone(&database) as Rc<dyn SqlDatabase>;
        let engine = FakeEngine::with(&["alpha"]);
        engine.failing.borrow_mut().insert("start".to_owned());
        let host = Host::open(engine, Rc::clone(&runtime), platform).await?;
        let (event, _) = host.create(&["alpha"], &["red"]).await?;
        host.deploy(&event).await?;
        database.exec(r#"UPDATE host_jobs SET body=replace(body,'start failed','cut \ud83d')"#)?;
        assert!(rows(&database, "host_jobs")?.concat().contains("ud83d"));
        let job = &host.store.event_jobs(&event)?[0];
        assert_eq!(job.error.as_deref(), Some("cut \u{fffd}"));
        host.engine.failing.borrow_mut().clear();
        let host = host.restart(runtime).await?;
        assert_eq!(host.statuses(&event)?["COMPLETE"], 1);
        Ok(())
    });
}

#[test]
fn sessions_of_the_release_before_go_on() -> Result<()> {
    let database = Rc::new(LocalDatabase::memory()?);
    opened(&database)?;
    database.exec(
        "UPDATE host_schema SET version=4;
        INSERT INTO host_sessions VALUES ('token','refresh',NULL,NULL,'host-key',1,1,1,100);",
    )?;
    let session = rows(&database, "host_sessions")?;
    opened(&database)?;
    assert_eq!(rows(&database, "host_schema")?, ["[5]"]);
    assert_eq!(rows(&database, "host_sessions")?, session);
    assert_eq!(session.len(), 1);
    Ok(())
}

/// Accounts with passwords, SAML and the history of disruptions, as they once were.
const RETIRED: &str = r#"
    CREATE TABLE host_saml_config(id INTEGER PRIMARY KEY CHECK(id=1), revision TEXT NOT NULL, body TEXT) STRICT;
    INSERT INTO host_saml_config VALUES (1,'revision-1','{"issuer":"https://idp.example.test"}');
    CREATE TABLE host_disruption_requests(
      event_id TEXT NOT NULL REFERENCES host_events(id), request_id TEXT NOT NULL,
      body TEXT NOT NULL, PRIMARY KEY(event_id, request_id)
    ) STRICT;
    INSERT INTO host_organizer_users VALUES
      ('user-1','admin','Admin','active',1,'$argon2id$v=19$hash',1),
      ('user-2','sso','Operator','active',1,'',1);
    INSERT INTO host_organizer_identities VALUES
      ('identity-1','local-password','local-host','admin','user-1'),
      ('identity-2','saml','https://idp.example.test','subject','user-2');
    INSERT INTO host_settings VALUES ('bootstrap_completed','true'), ('flag:saml','true');
"#;

#[test]
fn no_account_or_session_of_a_retired_sign_in_opens_the_console() {
    run(async {
        let database = Rc::new(LocalDatabase::memory()?);
        opened(&database)?;
        database.exec(RETIRED)?;
        let platform = TestPlatform::start();
        let now = platform.now.get();
        let retired = [
            "host_organizer_users",
            "host_organizer_identities",
            "host_saml_config",
            "host_disruption_requests",
        ];
        let kept = || -> Result<Vec<_>> {
            let tables = retired.iter().map(|table| rows(&database, table));
            tables.collect()
        };
        let before = kept()?;
        let runtime = Rc::clone(&database) as Rc<dyn SqlDatabase>;
        let host = Host::open(FakeEngine::with(&["alpha"]), runtime, platform).await?;
        // A session can still have come after the key of this host.
        for (token, user, identity, method) in [
            ("of-a-password", "user-1", "identity-1", "local-password"),
            ("of-saml", "user-2", "identity-2", "saml"),
        ] {
            database.query(
                "INSERT INTO host_sessions(token_hash,refresh_hash,user_id,identity_id,auth_method,auth_version,issued_at,last_seen,expires) VALUES (?,?,?,?,?,1,?,?,?)",
                params![sha256_hex(token), sha256_hex(method), user, identity, method, now, now, now + 3_600_000],
            )?;
        }
        for token in ["of-a-password", "of-saml"] {
            for path in ["/events", "/host/me"] {
                let answer = host.host.admin(request("GET", path, token, None)).await;
                assert_eq!(refusal(answer).0, 401, "{path}");
            }
        }
        for body in [
            json!({ "username": "admin", "password": "secret" }),
            json!({}),
        ] {
            let login = request("POST", "/host/login", "", Some(body));
            assert_eq!(refusal(host.host.admin(login).await).0, 401);
        }
        let me = host.admin("GET", "/host/me", None).await?.body;
        assert_eq!(me["authMethod"], "host-key");
        assert_eq!(me["user"], Value::Null);
        assert_eq!(kept()?, before);
        Ok(())
    });
}

// Captured once at 74d44a67 with support::MASTER_KEY and the synthetic test clock.
// Do not recreate the inputs with the version under test.
#[test]
fn secrets_and_portal_logins_issued_before_the_upgrade_still_open() -> Result<()> {
    use tenkacloud_core::auth::{PortalSession, PortalSessionSealer, Sealer};

    let secrets = Sealer::new(
        support::MASTER_KEY,
        b"TenkaCloud identity provider secret v1",
    )?;
    let stable = "Nci4roNzY6AFmntcUW_WZ83FeeMEjfV6rMBiILjLWtbIBfXSnOcYmbE";
    let random = "SjLfxmO19qwwygyIPZHwihbpT0gVOZD2evpuomjHHY6qnnIdDQUsWtk";
    let value = b"fixture-value";
    assert_eq!(secrets.seal_alike(value)?, stable);
    let other_key = Sealer::new(
        &sha256_hex(support::MASTER_KEY),
        b"TenkaCloud identity provider secret v1",
    )?;
    // The first 16 base64url characters encode the 12-byte nonce.
    assert_ne!(&other_key.seal_alike(value)?[..16], &stable[..16]);
    for ciphertext in [stable, random] {
        assert!(other_key.open(ciphertext).is_none());
        assert_eq!(secrets.open(ciphertext).as_deref(), Some(value.as_slice()));
        assert!(
            Sealer::new(support::MASTER_KEY, b"other purpose")?
                .open(ciphertext)
                .is_none()
        );
    }

    let login = PortalSessionSealer::new(support::MASTER_KEY, Some("cup"))?;
    let ticket = "tcps1.cup-8JkZIzOagknfy7b8VusB-X0tSwSpwf-IBBbBzfMSTDK9vYCQP_Jq2HQkUfDxOWR2MHeDRA";
    assert_eq!(
        login.open(ticket, support::START),
        PortalSession::Active {
            login_key: "sample-login-key".into()
        }
    );
    assert_eq!(
        login.open(ticket, 1_791_028_800_000),
        PortalSession::Expired
    );
    let other = PortalSessionSealer::new(support::MASTER_KEY, Some("other"))?;
    assert_eq!(other.open(ticket, support::START), PortalSession::Invalid);
    Ok(())
}

#[test]
fn a_pre_upgrade_organizer_login_authenticates_and_can_be_revoked() -> Result<()> {
    let database = Rc::new(LocalDatabase::memory()?);
    let store = opened(&database)?;
    store.rotate_organizer_key([7; 32])?;
    // token_hash and refresh_hash are the actual values read from the old host_sessions row.
    database.exec("INSERT INTO host_sessions
        (token_hash,refresh_hash,user_id,identity_id,auth_method,auth_version,issued_at,last_seen,expires)
        VALUES ('bee5e6b999eb38fc4ccf430d822d369690b3c7db2410b47e946ddb7bac269f83',
                'ba60c0ab8e37d231474d3e34d8f865bcd3202754908636c01fcb9e987543330b',
                NULL,NULL,'host-key',1,1790985600000,1790985600000,1791014400000)")?;
    let session = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJsb2NhbC1ob3N0IiwianRpIjoiT01VVnRpLW02R245N0U2ejM0am1wcXlPVXhWcVRheVFFNEQwSEIxb2ZJbyIsImlzcyI6InRlbmthY2xvdWQtbG9jYWwtaG9zdCIsImF1ZCI6Imhvc3QtY29uc29sZSIsImN1c3RvbTp1c2VyUm9sZSI6IlRlbmFudEFkbWluIiwiY3VzdG9tOm9yZ2FuaXplclJvbGUiOiJBZG1pbiIsImN1c3RvbTp0ZW5hbnRJZCI6ImN1cCIsImN1c3RvbTp0ZW5hbnROYW1lIjoiY3VwIiwiaWF0IjoxNzkwOTg1NjAwLCJleHAiOjE3OTEwMTQ0MDB9.iHjT_IYQvN-J7UEiAZFYbYBpXbJBdbiGch5kOtVX3AY";
    let refresh = "cup-AppIWwP2jmJeV22rt7KQgGq_LKSX-WLtgU2x89PfClQ";
    let principal = store.authenticate_admin(session, support::START)?;
    assert_eq!(principal.auth_method(), "host-key");
    assert!(
        store
            .authenticate_admin(session, 1_791_014_400_000)
            .is_err()
    );
    store.revoke_session(refresh)?;
    assert!(store.authenticate_admin(session, support::START).is_err());
    Ok(())
}
