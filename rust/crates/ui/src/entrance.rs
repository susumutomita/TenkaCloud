//! Only the public organization name goes in the path.
pub fn address(portal: &str, organization: Option<&str>) -> String {
    match organization {
        Some(org) => format!("{portal}/join/{org}"),
        None => format!("{portal}/join"),
    }
}
pub fn short(address: &str) -> Option<&str> {
    let typed = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"))
        .unwrap_or(address);
    (typed.chars().count() <= 40).then_some(typed)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_the_address_people_actually_type() {
        assert!(short(&address("http://192.168.1.10:5175", None)).is_some());
        assert!(
            short(&address(
                "https://a1b2c3d4e5.execute-api.ap-northeast-1.amazonaws.com",
                None
            ))
            .is_none()
        );
        assert!(short(&"a".repeat(40)).is_some());
        assert!(short(&"a".repeat(41)).is_none());
    }
}
