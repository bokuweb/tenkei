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

#[test]
fn conform_checks_saved_histories_and_required_edges() {
    let file = "npm/template/stock.itf.json";
    let mut trace: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    trace["states"].as_array_mut().unwrap().pop();
    let prefix = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(prefix.path(), trace.to_string()).unwrap();
    let run = |options: &[&str], script: &str| {
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["conform", "stock", "--trace"])
            .arg(prefix.path())
            .args(options)
            .args(["--", "sh", "-c", script])
            .output()
            .unwrap()
    };
    let script = r#"case "$(cat)" in
    '["start","reserve"]') echo '[{"remaining":1,"accepted":true},{"remaining":0,"accepted":true}]';;
    '["start","reserve","reserve"]') echo '[{"remaining":1,"accepted":true},{"remaining":0,"accepted":true},{"remaining":0,"accepted":false}]';;
    *) exit 1;;
    esac"#;
    let full = run(&["--trace", file, "--reference", file], script);
    assert!(full.status.success(), "{full:?}");
    let report: Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(report["matched"], 2);
    assert_eq!(report["transitions"]["matched"], 2);
    let partial = run(&["--reference", file], script);
    assert_eq!(partial.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&partial.stdout).unwrap();
    assert_eq!(report["transitions"]["missing"][0]["to"]["accepted"], false);
    assert_eq!(report["status"], "failed");
    let bad = run(&[], "echo '[]'");
    assert_eq!(bad.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(report["divergences"][0]["mismatch"]["step"], 0);
    assert_eq!(run(&[], "exit 1").status.code(), Some(2));
    assert_eq!(run(&["--timeout-ms", "0"], script).status.code(), Some(2));
}

#[test]
fn reviewed_edges_cannot_be_replaced_at_the_same_count() {
    let stock = "npm/template/stock.itf.json";
    let mut trace: Value = serde_json::from_str(&std::fs::read_to_string(stock).unwrap()).unwrap();
    let script = r#"cat >/dev/null
echo '[{"remaining":1,"accepted":true},{"remaining":0,"accepted":true},{"remaining":0,"accepted":false}]'"#;
    let run = |file: &str, baseline: Option<&std::path::Path>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tenkei"));
        cmd.args(["conform", "stock", "--trace", file]);
        if let Some(path) = baseline {
            cmd.arg("--coverage-base").arg(path);
        }
        cmd.args(["--", "sh", "-c", script]).output().unwrap()
    };
    let initial = run(stock, None);
    assert!(initial.status.success());
    let reviewed: Value = serde_json::from_slice(&initial.stdout).unwrap();
    let laws: Value =
        serde_json::from_str(include_str!("../npm/template/oracles/laws.json")).unwrap();
    let coverage = &laws[0]["conformance"];
    assert_eq!(reviewed["states"]["ids"], coverage["stateIds"]);
    assert_eq!(reviewed["transitions"]["ids"], coverage["transitionIds"]);
    assert_eq!(reviewed["historyIds"], coverage["historyIds"]);
    let base = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(base.path(), &initial.stdout).unwrap();
    assert!(run(stock, Some(base.path())).status.success());

    trace["states"][2]["command"] = json!("retry");
    let new = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(new.path(), trace.to_string()).unwrap();
    let changed = run(new.path().to_str().unwrap(), Some(base.path()));
    assert_eq!(changed.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(report["matched"], 1);
    assert_eq!(report["transitions"]["matched"], 2);
    assert_eq!(report["coverageLoss"]["states"], json!([]));
    assert_eq!(report["coverageLoss"]["histories"], reviewed["historyIds"]);
    assert_eq!(
        report["coverageLoss"]["transitions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(report["status"], "failed");

    let parsed: tenkei::conformance::Report = serde_json::from_value(report).unwrap();
    assert!(!parsed.passed());
    assert_eq!(parsed.coverage_loss.as_ref().unwrap().transitions.len(), 1);
    assert!(parsed.validate_baseline("stock").is_err());

    let mut rejected = reviewed.clone();
    rejected["status"] = json!("failed");
    assert!(
        !serde_json::from_value::<tenkei::conformance::Report>(rejected)
            .unwrap()
            .passed()
    );
    let mut previous = reviewed;
    for (key, value) in [
        ("law", json!("different")),
        ("status", json!("failed")),
        ("historyIds", json!([])),
        ("states", json!({})),
    ] {
        let mut invalid = previous.clone();
        invalid[key] = value;
        std::fs::write(base.path(), invalid.to_string()).unwrap();
        assert_eq!(run(stock, Some(base.path())).status.code(), Some(2));
    }
    previous["states"]["ids"] = json!([]);
    std::fs::write(base.path(), previous.to_string()).unwrap();
    assert_eq!(run(stock, Some(base.path())).status.code(), Some(2));
}
