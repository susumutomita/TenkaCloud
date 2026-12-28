//! Exact shapes of the identifiers this crate accepts from stored units, options and responses.

pub(crate) fn made_of(value: &str, sizes: std::ops::RangeInclusive<usize>, symbols: &str) -> bool {
    sizes.contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || symbols.as_bytes().contains(&byte))
}

fn digits(value: &str, sizes: std::ops::RangeInclusive<usize>) -> bool {
    sizes.contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn hex(value: &str, sizes: std::ops::RangeInclusive<usize>) -> bool {
    let digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    sizes.contains(&value.len()) && value.bytes().all(digit)
}

pub(crate) fn account(value: &str) -> bool {
    digits(value, 12..=12)
}

/// A commercial region identifier such as `ap-northeast-1`.
pub(crate) fn region(value: &str) -> bool {
    let mut parts = value.split('-');
    let (Some(area), Some(place), Some(number), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    matches!(
        area,
        "af" | "ap" | "ca" | "eu" | "il" | "me" | "mx" | "sa" | "us"
    ) && !place.is_empty()
        && place.bytes().all(|byte| byte.is_ascii_lowercase())
        && digits(number, 1..=2)
}

pub(crate) fn role_arn(value: &str) -> bool {
    value
        .strip_prefix("arn:aws:iam::")
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(number, role)| {
            account(number)
                && role
                    .strip_prefix("role/")
                    .is_some_and(|name| made_of(name, 1..=usize::MAX, "+=,.@_/-"))
        })
}

/// The ID of a virtual machine.
pub(crate) fn instance(value: &str) -> bool {
    let id = value.strip_prefix("i-");
    id.is_some_and(|id| hex(id, 8..=32))
}

pub(crate) fn operator_token(value: &str) -> bool {
    made_of(value, 32..=256, "_-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injected_or_foreign_identifiers_are_refused() {
        assert!(region("ap-northeast-1") && region("us-east-10"));
        for value in [
            "ap-northeast-1.evil.example",
            "us-gov-west-1",
            "cn-north-1",
            "ap--1",
            "ap-northeast-",
            "ap-northeast-100",
            "",
        ] {
            assert!(!region(value), "{value}");
        }
        assert!(role_arn("arn:aws:iam::000000000000:role/path/name+=,.@_-"));
        for value in [
            "arn:aws-us-gov:iam::000000000000:role/viewer",
            "arn:aws:iam::00000000000:role/viewer",
            "arn:aws:iam::000000000000:user/viewer",
            "arn:aws:iam::000000000000:role/",
            "arn:aws:iam::000000000000:role/a b",
            "https://evil.example",
        ] {
            assert!(!role_arn(value), "{value}");
        }
    }
}
