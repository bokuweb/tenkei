use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tenkei::verification::serial::SerialHistory;

fn expected(case: &str, last_writer_commits: bool) -> Value {
    let start = (case != "missing").then_some(1);
    let mut initial = json!({"x":start, "y":start, "mirrorX":start, "mirrorY":start});
    let mut a = json!({"id":"a", "reads":{"y":start}, "writes":{"x":2, "mirrorX":2}});
    let mut b = json!({"id":"b", "reads":{"x":start}, "writes":{"y":2, "mirrorY":2}});
    let writers = match case {
        "cycle" => {
            initial["z"] = json!(1);
            initial["mirrorZ"] = json!(1);
            b["reads"] = json!({"z":1});
            let c = json!({"id":"c", "reads":{"x":1}, "writes":{"z":2, "mirrorZ":2}});
            vec![a, b, c]
        }
        "independent" => {
            a["reads"] = json!({"x":1});
            b["reads"] = json!({"y":1});
            vec![a, b]
        }
        "reverse" => vec![b, a],
        _ => vec![a, b],
    };
    let mut attempts = vec![true; writers.len()];
    *attempts.last_mut().unwrap() = last_writer_commits;
    let mut committed = Vec::new();
    let mut snapshots = Vec::new();
    let mut state = initial.clone();
    for (tx, success) in writers.into_iter().zip(&attempts) {
        if *success {
            for (key, value) in tx["writes"].as_object().unwrap() {
                state[key] = value.clone();
            }
            committed.push(tx);
        }
        snapshots.push(state.clone());
    }
    if case == "repair" {
        attempts.push(true);
        committed.push(json!({"id":"repair", "reads":{}, "writes":initial}));
        snapshots.push(initial.clone());
    }
    json!({
        "history":{"initial":initial, "transactions":committed, "final":snapshots.last()},
        "attempts":attempts, "snapshots":snapshots
    })
}

fn check_pairs(history: &Value) {
    let transactions = history["transactions"].as_array().unwrap();
    for (omit, tx) in transactions.iter().enumerate() {
        let mut pair = history.clone();
        pair["transactions"].as_array_mut().unwrap().remove(omit);
        for key in tx["writes"].as_object().unwrap().keys() {
            pair["final"][key] = history["initial"][key].clone();
        }
        let pair: SerialHistory = serde_json::from_value(pair).unwrap();
        assert!(pair.audit().unwrap().serializable);
    }
}

#[test]
#[ignore = "builds both locked Fjall revisions around #346"]
fn concurrent_cross_reads_conflict_even_when_a_later_write_restores_the_keys() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for revision in ["before", "after"] {
        let target = root.join("target/fjall-version").join(revision);
        let status = Command::new(env!("CARGO"))
            .current_dir(root.join("benchmarks/oracles/fjall-version").join(revision))
            .args(["build", "--locked", "--bin", "fjall-serial", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success());
        let binary = target
            .join("debug")
            .join(format!("fjall-serial{}", std::env::consts::EXE_SUFFIX));

        let untracked = revision == "before";
        for (case, last_writer_commits) in [
            ("cycle", untracked),
            ("get", false),
            ("independent", true),
            ("skew", untracked),
            ("reverse", untracked),
            ("missing", untracked),
            ("repair", untracked),
        ] {
            let output = Command::new(&binary).arg(case).output().unwrap();
            assert!(
                output.status.success(),
                "{revision}/{case}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                actual,
                expected(case, last_writer_commits),
                "{revision}/{case}"
            );
            if case == "cycle" && untracked {
                check_pairs(&actual["history"]);
            }
            let history: SerialHistory = serde_json::from_value(actual["history"].clone()).unwrap();
            let report = history.audit().unwrap();
            let valid = !last_writer_commits || case == "independent";
            assert_eq!(report.serializable, valid, "{revision}/{case}");
            assert_eq!(report.order.is_some(), valid);
        }
    }
}
