//! Text that `yaml` 2.x, which earlier hosts used, wrote for the same documents. Retained
//! environments are compared with it byte for byte.

use serde_json::Value;
use tenkacloud_yaml::{Yaml, parse, stringify, stringify_without_aliases};

#[test]
fn output_equals_what_earlier_hosts_wrote() {
    for line in include_str!("golden.jsonl").lines() {
        let case: Value = serde_json::from_str(line).expect("case");
        let parsed = match case["text"].as_str() {
            Some(text) => parse(text).and_then(|document| document.value()),
            None => Ok(Yaml::from(case["json"].clone())),
        };
        if case["error"] == true {
            assert!(parsed.is_err(), "{line}");
            continue;
        }
        let value = parsed.expect(line);
        assert_eq!(stringify(&value), case["out"], "{line}");
        let flat = case.get("flat").unwrap_or(&case["out"]);
        assert_eq!(stringify_without_aliases(&value), *flat, "{line}");
    }
}
