//! AWS Signature Version 4 for the body-signed requests this host sends.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::{hex, iso, sha256_hex};

use tenkacloud_https::message::{Request, host_header};

/// Explicit credentials only; no profile, environment or metadata lookup exists in this crate.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    /// Unix milliseconds.
    pub expiration: Option<i64>,
}

fn mac(key: &[u8], message: &str) -> Result<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| Fault::internal("The signing key is unusable."))?;
    mac.update(message.as_bytes());
    Ok(mac.finalize().into_bytes().to_vec())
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
pub(crate) fn authorize(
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
    let day = &stamp[..8.min(stamp.len())];
    let digest = sha256_hex(&request.body);
    let host = host_header(&request.url);
    let mut request = request
        .header("host", host)
        .header("x-amz-date", stamp.clone());
    if let Some(token) = &credentials.session_token {
        request = request.header("x-amz-security-token", token.clone());
    }
    let mut headers: Vec<(String, String)> = request
        .headers
        .iter()
        .map(|(name, value)| {
            let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
            (name.to_ascii_lowercase(), value)
        })
        .collect();
    headers.sort();
    let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
    let signed = names.join(";");
    let canonical_headers: String = headers
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect();
    let canonical = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed}\n{digest}",
        request.method,
        request.url.path(),
        request.url.query().unwrap_or("")
    );
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let message = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
        sha256_hex(canonical)
    );
    let secret = format!("AWS4{}", credentials.secret_access_key);
    let key = [region, service, "aws4_request"]
        .iter()
        .try_fold(mac(secret.as_bytes(), day)?, |key, part| mac(&key, part))?;
    let signature = hex(&mac(&key, &message)?);
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
        credentials.access_key_id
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
