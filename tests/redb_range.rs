use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tenkei::verification::serial::SerialHistory;

fn audit(history: &Value) -> Option<Vec<String>> {
    let history: SerialHistory = serde_json::from_value(history.clone()).unwrap();
    history
        .audit()
        .unwrap()
        .order
        .map(|ids| ids.into_iter().map(str::to_owned).collect())
}

fn run(binary: &Path, case: &str) -> Value {
    let output = Command::new(binary).arg(case).output().unwrap();
    assert!(
        output.status.success(),
        "{case}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn build(fixture: &str, version: &str) -> std::path::PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let target = root.join("target").join(fixture).join(version);
    let status = Command::new(env!("CARGO"))
        .current_dir(root.join("benchmarks/oracles").join(fixture).join(version))
        .args(["build", "--locked", "--target-dir"])
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success());
    target
        .join("debug")
        .join(format!("{fixture}{}", std::env::consts::EXE_SUFFIX))
}

#[test]
#[ignore = "builds locked redb revisions around 28d63b9"]
fn real_ranges_and_snapshot_lifetimes() {
    for version in ["before", "after"] {
        let binary = build("redb-range", version);
        let sweep = run(&binary, "sweep");
        let histories = sweep.as_array().unwrap();
        assert_eq!(histories.len(), 49);
        let mut violations = 0;
        for history in histories {
            let range = &history["transactions"][0]["ranges"][0];
            let start = range["start"].as_str().unwrap();
            let end = range["end"].as_str().unwrap();
            let expected: Vec<_> = ["a", "c", "d", "e", "f", "g"]
                .into_iter()
                .filter(|key| start <= *key && *key < end)
                .map(|key| json!([key, key.as_bytes()[0] - b'a' + 1]))
                .collect();
            let valid = range["rows"] == json!(expected);
            assert_eq!(audit(history).is_some(), valid, "{version} {start}..{end}");
            violations += usize::from(!valid);
        }
        assert_eq!(violations, if version == "before" { 20 } else { 0 });
        assert!(audit(&run(&binary, "single")).is_some());
        let overlap = run(&binary, "overlap");
        let after = run(&binary, "after");
        assert_eq!(overlap["final"], after["final"]);
        assert_eq!(audit(&overlap).unwrap(), ["scan", "write"]);
        assert_eq!(audit(&after).unwrap(), ["write", "scan"]);
    }
}

#[test]
#[ignore = "builds locked redb revisions around f3ce110"]
fn scan_started_after_peer_commit_must_include_insert() {
    for version in ["before", "after"] {
        let binary = build("redb-peer", version);
        let mut peer = run(&binary, "peer");
        let local = run(&binary, "local");
        let concurrent = run(&binary, "concurrent");
        assert_eq!(peer["final"]["b"], 2);
        assert_eq!(peer["final"], local["final"]);
        assert_eq!(peer["final"], concurrent["final"]);
        assert_eq!(audit(&local).unwrap(), ["write", "scan"]);
        assert_eq!(audit(&concurrent).unwrap(), ["scan", "write"]);
        let rows = &peer["transactions"][1]["ranges"][0]["rows"];
        if version == "before" {
            assert_eq!(rows, &json!([["a", 1]]));
            assert_eq!(audit(&peer), None);
            for tx in peer["transactions"].as_array_mut().unwrap() {
                tx.as_object_mut().unwrap().remove("interval");
            }
            assert_eq!(audit(&peer).unwrap(), ["scan", "write"]);
        } else {
            assert_eq!(rows, &json!([["a", 1], ["b", 2]]));
            assert_eq!(audit(&peer).unwrap(), ["write", "scan"]);
        }
    }
}
