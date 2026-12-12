#![cfg(unix)]

use serde_json::{Value, json};
use std::process::{Command, Output};

fn driver(script: &str, timeout: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "check",
            "stock.no_oversell",
            "npm/template/stock.itf.json",
            "--timeout-ms",
            timeout,
            "--",
            "sh",
            "-c",
            script,
        ])
        .output()
        .unwrap()
}

#[test]
fn driver_only_receives_commands_and_returns_observations() {
    let result = driver(
        r#"test "$(cat)" = '["start","reserve","reserve"]' || exit 5
echo '[{"remaining":1,"accepted":true},{"remaining":0,"accepted":true},{"remaining":0,"accepted":false}]'"#,
        "5000",
    );
    assert!(result.status.success(), "{result:?}");
    let changed = driver(
        r#"echo '[{"remaining":1,"accepted":true},{"remaining":0,"accepted":true},{"remaining":-1,"accepted":true}]'"#,
        "5000",
    );
    assert_eq!(changed.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&changed.stderr).unwrap(),
        json!({"law":"stock.no_oversell","step":2,"path":"/accepted","expected":false,"actual":true})
    );
}

#[test]
fn driver_failures_are_not_law_violations() {
    for (script, timeout) in [
        ("exit 1", "5000"),
        ("echo broken", "5000"),
        ("sleep 5", "10"),
        ("echo '[]'", "0"),
    ] {
        let result = driver(script, timeout);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(!result.stderr.is_empty());
        assert!(result.stdout.is_empty());
        if script == "sleep 5" {
            assert!(String::from_utf8_lossy(&result.stderr).contains("timed out"));
        }
    }
}
