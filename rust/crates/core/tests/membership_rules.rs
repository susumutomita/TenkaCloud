//! Invitations and competitor accounts are decided before any external connection is used.
mod support;
use serde_json::json;
use std::rc::Rc;
use support::{FakeEngine, Host, MASTER_KEY, NoProbe, refusal, request, run};
use tenkacloud_core::{
    domain::{HostSettings, HostingDomain},
    engine::AccountConnection,
    error::{Result, refuse_as},
    front::Role,
};

struct Connection;
#[async_trait::async_trait(?Send)]
impl AccountConnection for Connection {
    fn region(&self) -> &str {
        "us-east-1"
    }
    fn operator_account_id(&self) -> &str {
        "111111111111"
    }
    fn external_id(&self) -> &str {
        "test"
    }
    fn opens_setup(&self) -> bool {
        true
    }
    async fn setup(&self, _: &str, accounts: Option<&[String]>) -> Result<String> {
        Ok(accounts.unwrap_or_default().join(","))
    }
    async fn verify(&self, _: &str, _: &str) -> Result<()> {
        panic!("registration never verifies")
    }
}
async fn shared() -> Result<Host> {
    let mut f = Host::start(FakeEngine::with(&["alpha"])).await?;
    let db = Rc::new(tenkacloud_sqlite::LocalDatabase::memory()?);
    f.store = Rc::new(tenkacloud_core::store::HostStore::open_referring(
        db, MASTER_KEY,
    )?);
    let mut settings = HostSettings::new(MASTER_KEY);
    settings.tenant = Some("cup".into());
    settings.account_connection = Some(Rc::new(Connection));
    f.host = HostingDomain::new(
        f.store.clone(),
        f.engine.clone(),
        f.platform.clone(),
        Rc::new(NoProbe),
        settings,
    )?;
    let key = f.host.rotate_organizer_key()?;
    let session = f
        .host
        .admin(request("POST", "/host/login", "", Some(json!({"key":key}))))
        .await?;
    f.organizer = session.body["accessToken"]
        .as_str()
        .expect("session")
        .to_owned();
    Ok(f)
}

#[test]
fn registration_checks_host_then_region_then_role_then_duplicates() {
    run(async {
        let f = shared().await?;
        let host = &f.host;
        let add = |body| {
            host.admin(request(
                "POST",
                "/admin/competitor-accounts",
                &f.organizer,
                Some(body),
            ))
        };
        let valid = json!({"awsAccountId":"222222222222"});
        add(valid.clone()).await?;
        for (body, status, kind, message) in [
            (
                json!({"awsAccountId":"short","region":"bad"}),
                422,
                "request_failed",
                "Use a 12-digit AWS account ID.",
            ),
            (
                json!({"awsAccountId":"111111111111","region":"bad"}),
                422,
                "hosting_account",
                "TenkaCloud itself runs in this AWS account. Whoever enters a problem's environment there may read its keys and data. Add this account on its own and accept that, or use a separate account.",
            ),
            (
                json!({"awsAccountId":"222222222222","region":"bad","competitorRoleName":"?"}),
                422,
                "request_failed",
                "This host deploys AWS problems in us-east-1.",
            ),
            (
                json!({"awsAccountId":"222222222222","competitorRoleName":"?"}),
                422,
                "request_failed",
                "Invalid competitor IAM role name.",
            ),
            (
                valid,
                409,
                "request_failed",
                "Competitor account is already registered.",
            ),
        ] {
            assert_eq!(
                refusal(add(body).await),
                (status, kind.into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn invitations_check_roster_before_quantity_and_membership_before_a_second_join() {
    run(async {
        let f = shared().await?;
        let (event, teams) = f.create(&["alpha"], &["red", "blue"]).await?;
        let host = &f.host;
        let invite = |body| host.admin(request("POST", "/invitations", &f.organizer, Some(body)));
        let setup = json!({"issuer":"https://id.example.org","clientId":"cup","participants":true});
        host.admin(request(
            "PUT",
            "/identity-provider",
            &f.organizer,
            Some(setup),
        ))
        .await?;
        for (body, status, message) in [
            (
                json!({"eventId":event,"teamIds":["missing"],"perTeam":51}),
                404,
                "Team not found in this event.",
            ),
            (
                json!({"eventId":event,"perTeam":51,"hours":0}),
                400,
                "Invite 1 to 50 people for each team at once.",
            ),
            (
                json!({"eventId":event,"hours":0}),
                400,
                "An invitation is valid for 1 to 720 hours.",
            ),
        ] {
            assert_eq!(
                refusal(invite(body).await),
                (status, "request_failed".into(), message.into())
            );
        }
        let identity = host.sign_in_with(Role::Participant, None)?;
        let mut old = identity.clone();
        old.client_id = "old".into();
        assert_eq!(
            host.enter(Role::Participant, &old, "alice", Some("unknown")),
            Err(refuse_as(
                409,
                "The organization changed its identity provider. Sign in again.",
                "identity_changed"
            ))
        );
        for (index, team) in teams.iter().enumerate() {
            let response = invite(json!({"eventId":event,"teamIds":[team.team_id]})).await?;
            let code = response.body["items"][0]["code"].as_str();
            assert_eq!(
                host.enter(Role::Admin, &identity, "alice", code),
                Err(refuse_as(
                    403,
                    "This invitation is for the other application: organizers and participants sign in at different addresses.",
                    "wrong_invitation"
                ))
            );
            let result = host.enter(Role::Participant, &identity, "alice", code);
            if index == 0 {
                result?;
            } else {
                assert_eq!(
                    result,
                    Err(refuse_as(
                        409,
                        "You already play for another team of this event. Ask the organizers to move you.",
                        "already_in_event"
                    ))
                );
            }
        }
        Ok(())
    });
}

#[test]
fn setup_selects_only_unverified_competitors_with_the_requested_role() {
    run(async {
        let f = shared().await?;
        let host = &f.host;
        let path = "/admin/competitor-accounts";
        let add = |body| host.admin(request("POST", path, &f.organizer, Some(body)));
        let response = add(json!({"awsAccountId":"111111111111","hostingAccount":true})).await?;
        let link = response.body["setup"]["organization"]
            .as_str()
            .unwrap_or_default();
        let token = link.strip_prefix("/setup/").expect("organization setup");
        add(json!({"awsAccountId":"222222222222","competitorRoleName":"other"})).await?;
        assert_eq!(
            host.open_setup(token).await,
            Err(refuse_as(
                409,
                "Every registered account is connected already.",
                "setup_done"
            ))
        );
        add(json!({"awsAccountId":"333333333333"})).await?;
        assert_eq!(host.open_setup(token).await?, "333333333333");
        Ok(())
    });
}

// Captured from the synthetic shared host on 74d44a67, before the RustCrypto update.
#[test]
fn a_pre_upgrade_setup_link_still_opens() {
    run(async {
        let f = shared().await?;
        let path = "/admin/competitor-accounts";
        let add = |body| {
            f.host
                .admin(request("POST", path, &f.organizer, Some(body)))
        };
        let response = add(json!({"awsAccountId":"111111111111","hostingAccount":true})).await?;
        let link = "/setup/cup--XUHWiFOIidhOps6mSCoN5sJAytCuofP0qtsz8_dCbZ7Indob3NlIjoib3JnYW5pemF0aW9uIiwicm9sZSI6IlRlbmthQ2xvdWQtQ29tcGV0aXRvckRlcGxveS1Sb2xlIiwidW50aWwiOjE3OTM1Nzc2MDAwMDB9";
        assert_eq!(response.body["setup"]["organization"], link);
        add(json!({"awsAccountId":"333333333333"})).await?;
        let token = link.strip_prefix("/setup/").expect("setup path");
        assert_eq!(f.host.open_setup(token).await?, "333333333333");
        let changed = token.replacen("cup--", "cup-A", 1);
        assert!(f.host.open_setup(&changed).await.is_err());
        Ok(())
    });
}

#[test]
fn a_used_invitation_and_the_last_owner_are_protected() {
    run(async {
        let f = shared().await?;
        let host = &f.host;
        let setup = json!({"issuer":"https://id.example.org","clientId":"cup"});
        let admin =
            |method, path: &str, body| host.admin(request(method, path, &f.organizer, body));
        admin("PUT", "/identity-provider", Some(setup)).await?;
        let identity = host.sign_in_with(Role::Admin, None)?;
        let invite = || admin("POST", "/invitations", Some(json!({"role":"Admin"})));
        let first = invite().await?;
        let second = invite().await?;
        let item = &first.body["items"][0];
        let (token, _) = host.enter(Role::Admin, &identity, "owner", item["code"].as_str())?;
        let repeat = second.body["items"][0]["code"].as_str();
        assert_eq!(
            host.enter(Role::Admin, &identity, "owner", repeat),
            Err(refuse_as(
                409,
                "You already organize as Admin. An owner can change that.",
                "already_organizer"
            ))
        );
        let member = host.admin(request("GET", "/members", &token, None)).await?;
        let id = member.body["items"][0]["memberId"]
            .as_str()
            .unwrap_or_default();
        let used = item["invitationId"].as_str().unwrap_or_default();
        for (method, path, body, status, kind, message) in [
            (
                "DELETE",
                format!("/invitations/{used}"),
                None,
                409,
                "request_failed",
                "This invitation was used. Show the person out instead.",
            ),
            (
                "DELETE",
                format!("/members/{id}/teams/unknown"),
                None,
                404,
                "request_failed",
                "This person does not play for that team.",
            ),
            (
                "PATCH",
                format!("/members/{id}"),
                Some(json!({"role":"Viewer","label":""})),
                409,
                "last_owner",
                "Invite another owner first: the organization would be left without one.",
            ),
        ] {
            assert_eq!(
                refusal(host.admin(request(method, &path, &token, body)).await),
                (status, kind.into(), message.into())
            );
        }
        Ok(())
    });
}

#[test]
fn a_company_event_accepts_many_identities_through_one_entrance() {
    run(async {
        let f = shared().await?;
        let (event, _) = f.create(&["alpha"], &["red", "blue"]).await?;
        let path = format!("/events/{event}/entrance");
        let room = f
            .admin(
                "POST",
                &path,
                Some(json!({"action":"open","mode":"choose"})),
            )
            .await?
            .body;
        f.admin(
            "PUT",
            "/identity-provider",
            Some(json!({"issuer":"https://id.example.org","clientId":"cup","participants":true})),
        )
        .await?;
        let identity = f.host.sign_in_with(Role::Admin, None)?;
        let owner = f
            .admin("POST", "/invitations", Some(json!({"role":"Admin"})))
            .await?;
        f.host.enter(
            Role::Admin,
            &identity,
            "owner",
            owner.body["items"][0]["code"].as_str(),
        )?;
        for name in ["first", "second"] {
            let body = json!({"ticket":room["link"],"clientId":"a".repeat(64),"name":name});
            let entry = |token| {
                f.host.participant(request(
                    "POST",
                    "/portal/entrance",
                    token,
                    Some(body.clone()),
                ))
            };
            let response = entry("").await?.body;
            assert!(response.get("token").is_none());
            let same = response["signIn"].as_str();
            let identity = f.host.sign_in_with(Role::Participant, same)?;
            let (session, _) = f.host.enter(Role::Participant, &identity, name, same)?;
            let signed = entry(&session).await?.body;
            let personal = signed["token"].as_str().expect("session");
            let me = f
                .host
                .participant(request("GET", "/portal/person", personal, None))
                .await?;
            assert_eq!(me.body["name"], name);
        }
        Ok(())
    })
}
