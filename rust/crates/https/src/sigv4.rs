//! AWS Signature Version 4 for requests whose body is signed too.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::{hex, iso, sha256_hex};

use crate::message::{Request, host_header};

/// Explicit credentials only; nothing looks for them in a profile, the environment or a metadata service.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    /// Unix milliseconds.
    pub expiration: Option<i64>,
}

/// The SHA-256 HMAC of `message`.
pub fn mac(key: &[u8], message: &str) -> Result<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| Fault::internal("The signing key is unusable."))?;
    mac.update(message.as_bytes());
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Everything that a signature covers, and the hour and place it is for.
pub struct Signable<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    /// Lower-case names, sorted, with their values.
    pub headers: &'a [(String, String)],
    /// The SHA-256 of the body, in hexadecimal.
    pub digest: &'a str,
    /// `YYYYMMDDTHHMMSSZ`.
    pub stamp: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

impl Signable<'_> {
    pub fn scope(&self) -> String {
        let day = self.stamp.get(..8).unwrap_or_default();
        format!("{day}/{}/{}/aws4_request", self.region, self.service)
    }
    pub fn signed_headers(&self) -> String {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        names.join(";")
    }
    pub fn signature(&self, secret_access_key: &str) -> Result<String> {
        let mut canonical = format!("{}\n{}\n{}\n", self.method, self.path, self.query);
        for (name, value) in self.headers {
            let value: Vec<&str> = value.split_whitespace().collect();
            canonical += &format!("{name}:{}\n", value.join(" "));
        }
        canonical += &format!("\n{}\n{}", self.signed_headers(), self.digest);
        let message = format!(
            "AWS4-HMAC-SHA256\n{}\n{}\n{}",
            self.stamp,
            self.scope(),
            sha256_hex(canonical)
        );
        let key = format!("AWS4{secret_access_key}").into_bytes();
        let scope = self.scope();
        let key = scope
            .split('/')
            .try_fold(key, |key, part| mac(&key, part))?;
        Ok(hex(&mac(&key, &message)?))
    }
}

/// Adds `x-amz-date`, `x-amz-content-sha256`, the session token and `authorization`, covering every
/// header already on the request. The URL must have an unreserved path and no query.
pub fn sign(
    request: Request,
    credentials: &Credentials,
    region: &str,
    service: &str,
    now: i64,
) -> Result<Request> {
    let digest = sha256_hex(&request.body);
    let request = request.header("x-amz-content-sha256", digest);
    authorize(request, credentials, region, service, now)
}

/// Like [`sign`], without naming the digest of the body in a header of its own. A query must have
/// its parameters sorted, and nothing in it that needs to be escaped.
pub fn authorize(
    request: Request,
    credentials: &Credentials,
    region: &str,
    service: &str,
    now: i64,
) -> Result<Request> {
    let stamp: String = iso(now)
        .chars()
        .filter(|character| !matches!(character, '-' | ':'))
        .collect();
    let stamp = format!("{}Z", stamp.split('.').next().unwrap_or(""));
    let host = host_header(&request.url);
    let mut request = request
        .header("host", host)
        .header("x-amz-date", stamp.clone());
    if let Some(token) = &credentials.session_token {
        request = request.header("x-amz-security-token", token.clone());
    }
    let lower = |(name, value): &(String, String)| (name.to_ascii_lowercase(), value.clone());
    let mut headers: Vec<(String, String)> = request.headers.iter().map(lower).collect();
    headers.sort();
    let signable = Signable {
        method: request.method,
        path: request.url.path(),
        query: request.url.query().unwrap_or(""),
        headers: &headers,
        digest: &sha256_hex(&request.body),
        stamp: &stamp,
        region,
        service,
    };
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        credentials.access_key_id,
        signable.scope(),
        signable.signed_headers(),
        signable.signature(&credentials.secret_access_key)?
    );
    Ok(request.header("authorization", authorization))
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::*;

    /// The vector `get-vanilla-query-order-key-case` that AWS publishes.
    #[test]
    fn a_query_is_signed_as_aws_says() {
        let url = Url::parse("https://example.amazonaws.com/?Param1=value1&Param2=value2").unwrap();
        let credentials = Credentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
            expiration: None,
        };
        let now = 1_440_938_160_000;
        let signed = authorize(Request::get(url), &credentials, "us-east-1", "service", now);
        let signature = "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500";
        assert_eq!(
            signed.unwrap().header_value("authorization"),
            Some(&*format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
                 SignedHeaders=host;x-amz-date, Signature={signature}"
            ))
        );
    }

    #[test]
    fn signatures_equal_the_smithy_signer() {
        let url = Url::parse("http://127.0.0.1:4566/_simulator/v1/console-handoffs").unwrap();
        let request = Request::post(url, r#"{"Region":"ap-northeast-1"}"#)
            .header("Content-Type", "application/json");
        let mut credentials = Credentials {
            access_key_id: "AKID".into(),
            secret_access_key: "secret".into(),
            session_token: Some("token".into()),
            expiration: None,
        };
        let now = 1_790_726_400_123;
        let signed = sign(request.clone(), &credentials, "ap-northeast-1", "sts", now).unwrap();
        assert_eq!(signed.header_value("x-amz-date"), Some("20260930T000000Z"));
        assert_eq!(
            signed.header_value("authorization"),
            Some(
                "AWS4-HMAC-SHA256 Credential=AKID/20260930/ap-northeast-1/sts/aws4_request, \
                 SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-security-token, \
                 Signature=ed85cb1ba4c3e48c7d69c64d5f52b6e28664cb5c6467ab50d6d915e299fb081b"
            )
        );
        credentials.session_token = None;
        let signed = sign(request, &credentials, "ap-northeast-1", "sts", now).unwrap();
        assert_eq!(
            signed.header_value("authorization"),
            Some(
                "AWS4-HMAC-SHA256 Credential=AKID/20260930/ap-northeast-1/sts/aws4_request, \
                 SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date, \
                 Signature=edf292af34c2b0327010b70ca52907b3b0f405e53e1dc2ff5319c9e54739aa59"
            )
        );
    }
}
