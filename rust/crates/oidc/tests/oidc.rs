//! What an identity provider and Cloudflare Access say, and what is believed of it.

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_oidc::{Attempt, Client, Expected, KeySet, Provider, Rejection, valid_issuer};
use url::Url;

use support::{CLIENT, ISSUER, IdentityProvider, SECRET, published, sign, signing_key};

const REDIRECT: &str = "https://admin.example/auth/callback";

#[derive(Default)]
struct Machine {
    now: Cell<i64>,
    drawn: Cell<u8>,
    log: RefCell<Vec<String>>,
}

impl Platform for Machine {
    fn now(&self) -> i64 {
        self.now.get()
    }
    fn random(&self, out: &mut [u8]) {
        self.drawn.set(self.drawn.get() + 1);
        out.fill(self.drawn.get());
    }
    fn log(&self, message: &str) {
        self.log.borrow_mut().push(message.to_owned());
    }
    fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {}
    fn sleep(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(std::future::ready(false))
    }
}

struct Stage {
    machine: Rc<Machine>,
    idp: Rc<IdentityProvider>,
    client: Client,
    provider: Provider,
}

fn stage() -> Stage {
    let machine = Rc::new(Machine::default());
    machine.now.set(1_800_000_000_000);
    let idp = IdentityProvider::new(Rc::clone(&machine) as _);
    Stage {
        client: Client::new(Rc::clone(&idp) as _, Rc::clone(&machine) as _),
        idp,
        machine,
        provider: Provider {
            issuer: ISSUER.to_owned(),
            client_id: CLIENT.to_owned(),
            client_secret: Some(SECRET.to_owned()),
        },
    }
}

impl Stage {
    async fn sign_in(&self, subject: &str) -> Result<String> {
        let attempt = Attempt::begin(&*self.machine);
        let url = self.client.begin(&self.provider, REDIRECT, &attempt);
        let back = self.idp.sign_in(url.await?.as_str(), subject);
        let mut given = back.query_pairs();
        let code = given.next().expect("code").1.into_owned();
        assert_eq!(given.next().expect("state").1, attempt.state);
        let provider = &self.provider;
        self.client
            .complete(provider, REDIRECT, &attempt, &code)
            .await
    }
    async fn forged(&self, change: impl Fn(&mut Value) + 'static) -> u16 {
        *self.idp.forge.borrow_mut() = Some(Box::new(change));
        refused(self.sign_in("mallory").await)
    }
}

fn refused<T>(result: Result<T>) -> u16 {
    match result {
        Err(Fault::Host(error)) => error.status,
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("accepted"),
    }
}

/// The examples of RFC 7515, A.2 and A.3: made by someone else, at a known time.
#[test]
fn the_published_examples_are_checked_as_their_authors_meant() {
    let rsa = json!({ "keys": [{ "kty": "RSA", "e": "AQAB", "n": concat!(
        "ofgWCuLjybRlzo0tZWJjNiuSfb4p4fAkd_wWJcyQoTbji9k0l8W26mPddxHmfHQp-Vaw-4qPCJrcS2mJPMEzP1Pt0",
        "Bm4d4QlL-yRT-SFd2lZS-pCgNMsD1W_YpRPEwOWvG6b32690r2jZ47soMZo9wGzjb_7OMg0LOL-bSf63kpaSHSXnd",
        "S5z5rexMdbBYUsLA9e-KXBdQOS-UTo7WTBEMa2R2CapHg665xsmtdVMTBQY4uDZlxvb3qCo5ZwKh9kG4LT6_I5IhlJ",
        "H7aGhyxXFvUK-DWNmoudF8NAco9_h9iaGNj8q2ethFkMLs91kzk2PAcDTW9gb54h4FRWyuXpoQ",
    ) }] });
    let payload = "eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ";
    let by_rsa = concat!(
        "cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2",
        "Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQ",
        "BMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6Ie",
        "YI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw",
    );
    let curve = json!({ "keys": [{
        "kty": "EC", "crv": "P-256",
        "x": "f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU",
        "y": "x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0",
    }] });
    let by_curve =
        "DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q";
    let expected = Expected {
        issuer: "joe",
        audience: "nobody named one",
        nonce: None,
    };
    for (keys, header, other, signature) in [
        (&rsa, "eyJhbGciOiJSUzI1NiJ9", &curve, by_rsa),
        (&curve, "eyJhbGciOiJFUzI1NiJ9", &rsa, by_curve),
    ] {
        let token = format!("{header}.{payload}.{signature}");
        let verify = |keys: &Value, token: &str| {
            let keys = KeySet::read(keys);
            keys.verify(token, &expected, 1_300_819_000_000)
        };
        // Genuine, but for no audience: the signature was right.
        assert_eq!(verify(keys, &token), Err(Rejection::Audience));
        assert_eq!(verify(other, &token), Err(Rejection::UnknownKey));
        // Another payload under the same signature.
        let altered = token.replacen(".eyJpc3Mi", ".eyJpc3Ni", 1);
        assert_eq!(verify(keys, &altered), Err(Rejection::Signature));
    }
}

#[tokio::test]
async fn a_person_who_signed_in_is_known_by_their_subject_only() -> Result<()> {
    let stage = stage();
    assert_eq!(stage.sign_in("00u1").await?, "00u1");
    assert_eq!(stage.sign_in("00u2").await?, "00u2");
    // What the provider published is not asked for again each time.
    let asked = stage.idp.asked.borrow();
    let configuration = "/.well-known/openid-configuration";
    assert_eq!(*asked, [configuration, "/token", "/keys", "/token"]);
    assert_eq!(*stage.machine.log.borrow(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn an_answer_that_is_not_for_this_attempt_is_refused() -> Result<()> {
    let stage = stage();
    let now = stage.machine.now.get() / 1000;
    assert_eq!(
        stage.forged(|token| token["aud"] = json!("another")).await,
        401
    );
    assert_eq!(
        stage
            .forged(|token| token["aud"] = json!([CLIENT, "b"]))
            .await,
        401
    );
    assert_eq!(
        stage.forged(|token| token["azp"] = json!("another")).await,
        401
    );
    assert_eq!(
        stage
            .forged(|token| token["iss"] = json!("https://b.example"))
            .await,
        401
    );
    assert_eq!(
        stage
            .forged(move |token| token["exp"] = json!(now - 61))
            .await,
        401
    );
    assert_eq!(
        stage
            .forged(move |token| token["iat"] = json!(now + 61))
            .await,
        401
    );
    assert_eq!(
        stage
            .forged(|token| token["nonce"] = json!("replayed"))
            .await,
        401
    );
    assert_eq!(stage.forged(|token| token["sub"] = json!("")).await, 401);
    let log = stage.machine.log.borrow().join("\n");
    assert!(log.contains("another application") && log.contains("another attempt"));
    assert!(!log.contains("mallory") && !log.contains("eyJ"), "{log}");
    drop(log);

    // A code belongs to the browser that began: it kept the verifier.
    let attempt = Attempt::begin(&*stage.machine);
    let url = stage
        .client
        .begin(&stage.provider, REDIRECT, &attempt)
        .await?;
    let back = stage.idp.sign_in(url.as_str(), "00u1");
    let code = back.query_pairs().next().expect("code").1.into_owned();
    let another = Attempt::begin(&*stage.machine);
    let stolen = stage
        .client
        .complete(&stage.provider, REDIRECT, &another, &code);
    assert_eq!(refused(stolen.await), 401);
    Ok(())
}

#[tokio::test]
async fn new_keys_are_found_and_an_outage_is_said() -> Result<()> {
    let stage = stage();
    stage.sign_in("00u1").await?;
    stage.idp.rotate("second", 9);
    // Asked again soon, but not for every token.
    assert_eq!(refused(stage.sign_in("00u1").await), 401);
    stage.machine.now.set(stage.machine.now.get() + 30_000);
    assert_eq!(stage.sign_in("00u1").await?, "00u1");
    stage.idp.down.set(true);
    assert_eq!(refused(stage.sign_in("00u1").await), 503);
    stage.idp.down.set(false);
    assert_eq!(stage.sign_in("00u1").await?, "00u1");

    let mut provider = stage.provider.clone();
    provider.issuer.push('/');
    let attempt = Attempt::begin(&*stage.machine);
    // Its description names the issuer without the slash: that is another one.
    let begun = stage.client.begin(&provider, REDIRECT, &attempt);
    assert_eq!(refused(begun.await), 503);
    for issuer in [
        "http://login.example",
        "https://a:b@login.example",
        "login.example",
        "https://login.example?x=1",
    ] {
        assert!(!valid_issuer(issuer), "{issuer}");
    }
    assert!(valid_issuer(ISSUER) && valid_issuer("http://127.0.0.1:8080"));
    Ok(())
}

struct Access(Cell<bool>);

#[async_trait(?Send)]
impl Transport for Access {
    async fn send(&self, request: Request) -> Result<Response> {
        let certs = "https://customer.cloudflareaccess.com/cdn-cgi/access/certs";
        assert_eq!(request.url, Url::parse(certs).expect("address"));
        let status = if self.0.get() { 200 } else { 530 };
        let keys = published("access", &signing_key(3)).to_string();
        Ok(Response::new(status, keys))
    }
    fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn only_an_assertion_that_access_signed_for_this_application_admits() -> Result<()> {
    let machine = Rc::new(Machine::default());
    machine.now.set(1_800_000_000_000);
    let access = Rc::new(Access(Cell::new(true)));
    let client = Client::new(Rc::clone(&access) as _, Rc::clone(&machine) as _);
    let now = machine.now.get() / 1000;
    let genuine = json!({
        "iss": "https://customer.cloudflareaccess.com", "aud": ["tag"], "type": "app",
        "exp": now + 60, "nbf": now - 60, "iat": now - 60, "sub": "7335d417", "email": "a@b.example",
    });
    let with = |field: &str, value: Value| {
        let mut claims = genuine.clone();
        claims[field] = value;
        claims
    };
    let admitted = async |claims: &Value, seed: u8| {
        let assertion = sign("access", &signing_key(seed), claims);
        client.admitted("customer", "tag", &assertion).await
    };
    admitted(&genuine, 3).await?;
    assert_eq!(
        refused(admitted(&genuine, 4).await),
        403,
        "signed by someone else"
    );
    for claims in [
        with("aud", json!(["another application"])),
        with("iss", json!("https://attacker.cloudflareaccess.com")),
        with("exp", json!(now - 120)),
        with("nbf", json!(now + 120)),
    ] {
        assert_eq!(refused(admitted(&claims, 3).await), 403);
    }
    for assertion in ["", "customer@b.example", "a.b.c"] {
        let answer = client.admitted("customer", "tag", assertion).await;
        assert_eq!(refused(answer), 403);
    }
    // What was checked is known for a while, but not longer than it is valid.
    access.0.set(false);
    machine.now.set(machine.now.get() + 59_000);
    admitted(&genuine, 3).await?;
    machine.now.set(machine.now.get() + 62_000);
    assert_eq!(refused(admitted(&genuine, 3).await), 403);
    // Without the keys nobody is let through.
    machine.now.set(machine.now.get() + 11 * 60_000);
    assert_eq!(
        refused(admitted(&with("exp", json!(now + 9999)), 3).await),
        503
    );
    Ok(())
}
