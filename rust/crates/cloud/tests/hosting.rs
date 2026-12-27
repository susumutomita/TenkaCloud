//! What a command and the function itself do in the operator's own account.
#![allow(clippy::unwrap_used, reason = "a failed expectation is a failed test")]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use support::platform;
use tenkacloud_cloud::{Credentials, Identity, OwnAccount};
use tenkacloud_core::error::Result;
use tenkacloud_core::platform::Platform as _;
use tenkacloud_https::message::{Request, Response, Transport};

/// Says the same to whatever is asked.
struct Saying(u16, &'static str, RefCell<Vec<Request>>);

#[async_trait(?Send)]
impl Transport for Saying {
    async fn send(&self, request: Request) -> Result<Response> {
        self.2.borrow_mut().push(request);
        Ok(Response::new(self.0, self.1))
    }
    fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

fn account(status: u16, answer: &'static str) -> (Rc<Saying>, OwnAccount) {
    let transport = Rc::new(Saying(status, answer, RefCell::default()));
    let credentials = Credentials {
        access_key_id: "AKID".into(),
        secret_access_key: "secret".into(),
        session_token: None,
        expiration: None,
    };
    let own = OwnAccount::new(
        Rc::clone(&transport) as _,
        platform(),
        None,
        "ap-northeast-1",
        Identity::Fixed(credentials),
    );
    (transport, own)
}

#[tokio::test]
async fn a_secret_that_is_missing_differs_from_one_that_nobody_may_read() -> Result<()> {
    let missing = r#"{"__type":"ParameterNotFound"}"#;
    assert_eq!(account(400, missing).1.secret("/a").await?, None);
    let denied = r#"{"__type":"AccessDeniedException","message":"not authorized"}"#;
    let denied = account(400, denied).1.secret("/a").await;
    assert!(denied.is_err_and(|error| error.to_string().contains("not authorized")));
    let known = r#"{"Parameter":{"Value":"kept"}}"#;
    let (asked, own) = account(200, known);
    assert_eq!(own.secret("/a").await?.as_deref(), Some("kept"));
    let asked = asked.2.borrow();
    assert_eq!(
        asked[0].url.as_str(),
        "https://ssm.ap-northeast-1.amazonaws.com/"
    );
    Ok(())
}

#[tokio::test]
async fn a_region_that_the_organization_forbids_differs_from_a_missing_permission() -> Result<()> {
    let forbidden = r#"{"Message":"User: arn:aws:sts::1:assumed-role/a/b is not authorized to perform: lambda:GetAccountSettings on resource: * with an explicit deny in a service control policy: arn:aws:organizations::2:policy/o-1/service_control_policy/p-1"}"#;
    let (asked, own) = account(403, forbidden);
    assert!(!own.elsewhere("us-east-1").allowed().await?);
    let asked = asked.2.take();
    assert_eq!(
        asked[0].url.as_str(),
        "https://lambda.us-east-1.amazonaws.com/2016-08-19/account-settings/"
    );
    let missing = r#"{"Message":"User: arn:aws:iam::1:user/a is not authorized to perform: lambda:GetAccountSettings on resource: *"}"#;
    assert!(account(403, missing).1.allowed().await?);
    assert!(account(200, "{}").1.allowed().await?);
    Ok(())
}

#[tokio::test]
async fn a_session_that_ends_soon_is_renewed_before_the_next_request() -> Result<()> {
    let transport = Rc::new(Saying(200, "{}", RefCell::default()));
    let issued = Rc::new(RefCell::new(0));
    let provider = {
        let issued = Rc::clone(&issued);
        Rc::new(move || {
            *issued.borrow_mut() += 1;
            let number = *issued.borrow();
            // The first one has less than the five minutes that a request may need.
            let left = if number == 1 { 60_000 } else { 900_000 };
            let credentials = Credentials {
                access_key_id: format!("AKID{number}"),
                secret_access_key: "secret".into(),
                session_token: Some("token".into()),
                expiration: Some(platform().now() + left),
            };
            Box::pin(std::future::ready(Ok(credentials))) as LocalBoxFuture<'static, _>
        })
    };
    let identity = Identity::session(provider);
    let own = OwnAccount::new(
        Rc::clone(&transport) as _,
        platform(),
        None,
        "eu-west-1",
        identity,
    );
    for _ in 0..3 {
        own.allowed().await?;
    }
    let asked = transport.2.borrow();
    let by = |request: &Request| {
        let mut headers = request.headers.iter();
        let signed = headers.find(|(name, _)| name.eq_ignore_ascii_case("authorization"));
        let (_, signed) = signed.unwrap();
        signed.split(['=', '/']).nth(1).unwrap().to_owned()
    };
    assert_eq!(
        asked.iter().map(by).collect::<Vec<_>>(),
        ["AKID1", "AKID2", "AKID2"]
    );
    Ok(())
}

#[tokio::test]
async fn what_a_service_of_aws_refuses_is_said() {
    let denied = "<Error><Code>AccessDenied</Code><Message>No.</Message></Error>";
    let (asked, own) = account(403, denied);
    let refused = own.upload("bucket", "a.zip", b"zip".to_vec()).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "PutObject failed: AccessDenied: No."
    );
    let asked = asked.2.take();
    assert_eq!(
        (asked[0].method, asked[0].url.as_str()),
        (
            "PUT",
            "https://s3.ap-northeast-1.amazonaws.com/bucket/a.zip"
        )
    );
    let (_, own) = account(404, r#"{"message":"Invalid stage identifier specified"}"#);
    let refused = own.limit("a1", 1, 1).await.unwrap_err().to_string();
    assert!(refused.contains("Invalid stage identifier"), "{refused}");
}

#[tokio::test]
async fn looking_for_a_service_never_deletes_what_is_left_of_it() -> Result<()> {
    const FAILED: &str = "<DescribeStacksResponse><DescribeStacksResult><Stacks><member>\
        <StackName>tenkacloud-play</StackName><StackStatus>DELETE_FAILED</StackStatus>\
        <Tags><member><Key>TenkaCloud:Service</Key><Value>tenkacloud-play</Value></member></Tags>\
        <Outputs><member><OutputKey>Bucket</OutputKey><OutputValue>code</OutputValue></member></Outputs>\
        <Parameters><member><ParameterKey>DatabaseUrl</ParameterKey><ParameterValue>https://a</ParameterValue></member></Parameters>\
        </member></Stacks></DescribeStacksResult></DescribeStacksResponse>";
    let (asked, own) = account(200, FAILED);
    let deleted = || {
        let asked = asked.2.borrow();
        let mut bodies = asked
            .iter()
            .map(|asked| String::from_utf8_lossy(&asked.body));
        bodies.any(|body| body.contains("Action=DeleteStack"))
    };
    let found = own.hosted("tenkacloud-play").await?.unwrap();
    assert!(found.failed && !deleted());
    // Removing it still finds what has to be emptied first.
    assert_eq!(found.outputs, [("Bucket".to_owned(), "code".to_owned())]);
    let parameter = ("DatabaseUrl".to_owned(), "https://a".to_owned());
    assert_eq!(found.parameters, [parameter]);
    let again = own.host("tenkacloud-play", "", Vec::new()).await.err();
    let again = again.map(|error| error.to_string()).unwrap_or_default();
    assert!(again.contains("is not deleted"), "{again}");
    assert!(deleted());
    Ok(())
}

#[tokio::test]
async fn a_stack_of_somebody_else_stays_as_it_is() -> Result<()> {
    const FOREIGN: &str = "<DescribeStacksResponse><DescribeStacksResult><Stacks><member>\
        <StackName>tenkacloud-play</StackName><StackStatus>ROLLBACK_COMPLETE</StackStatus>\
        </member></Stacks></DescribeStacksResult></DescribeStacksResponse>";
    let (asked, own) = account(200, FOREIGN);
    for refused in [
        own.hosted("tenkacloud-play").await.err(),
        own.host("tenkacloud-play", "", Vec::new()).await.err(),
    ] {
        let refused = refused.map(|error| error.to_string()).unwrap_or_default();
        assert!(
            refused.contains("is not a service of TenkaCloud"),
            "{refused}"
        );
    }
    // Not even the deletion that a stack needs whose creation failed.
    for asked in asked.2.borrow().iter() {
        let body = String::from_utf8_lossy(&asked.body).into_owned();
        assert!(body.contains("Action=DescribeStacks"), "{body}");
    }
    Ok(())
}
