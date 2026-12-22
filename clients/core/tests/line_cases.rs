//! Shared command-line cases: the Rust parser must agree with protocol/line-cases.json.
//! The Python side runs the same file (tests/test_line_cases.py). Cases marked with
//! "drift" are known disagreements and are skipped here until one side is fixed; cases with
//! "scope": "brain" are lines only the Python brain parses (it never sends them to the client).

use opendive_client_core::lines::parse;
use serde_json::Value;

#[test]
fn rust_parser_matches_shared_line_cases() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../protocol/line-cases.json")).expect("line-cases.json parses");
    assert!(cases.len() >= 60, "expected at least 60 cases, got {}", cases.len());

    let mut failures = Vec::new();
    let mut checked = 0;
    for case in &cases {
        if case.get("drift").is_some() || case.get("scope").is_some() {
            continue;
        }
        let line = case["line"].as_str().expect("line is a string");
        let ok = case["ok"].as_bool().expect("ok is a bool");
        checked += 1;
        if parse(line).is_ok() != ok {
            failures.push(format!("{line:?} expected ok={ok}"));
        }
    }
    assert!(checked > 0);
    assert!(
        failures.is_empty(),
        "parser disagrees with shared cases:\n{}",
        failures.join("\n")
    );
}
