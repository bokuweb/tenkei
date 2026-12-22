use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tenkei::campaign::{Checkpoint, History, Observation, verify_determinism};

fn replay(binary: &Path, revision: &str, case: &str, initial: Option<u32>, current: u32) {
    let history = History {
        id: case.into(),
        seed: None,
        commands: vec![
            json!("stage"),
            json!(if initial.is_some() { "delete" } else { "noop" }),
            json!("insert"),
            json!("commit"),
        ],
    };
    let expected = [
        json!({"size":initial, "result":null}),
        json!({"size":null, "result":null}),
        json!({"size":current, "result":null}),
        json!({"size":current, "result":current, "attempts":[0,1]}),
    ];
    let stale = revision == "before" && case != "get";
    let result = verify_determinism(
        "fjall.retry_after_item_change",
        &history,
        &|commands| {
            Ok(Some(
                commands
                    .iter()
                    .enumerate()
                    .map(|(step, command)| Checkpoint {
                        step,
                        name: command.as_str().unwrap().into(),
                        expected: expected[step].clone(),
                    })
                    .collect(),
            ))
        },
        &|| {
            let output = Command::new(binary).arg(case).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let rows: Vec<Value> = serde_json::Deserializer::from_slice(&output.stdout)
                .into_iter()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(rows.len(), history.commands.len());
            if stale {
                assert_eq!(
                    rows[3],
                    json!({"size":current, "result":initial, "attempts":[1]}),
                    "{revision}/{case}"
                );
            }
            let mut rows = rows.into_iter();
            Ok(move |_: &Value| Ok(Observation::from(rows.next().unwrap())))
        },
    )
    .unwrap();
    if stale {
        let violation = result.violation.unwrap();
        assert_eq!(violation.checkpoint, "commit");
        assert_eq!(violation.mismatch.path, "/attempts/0");
        assert_eq!(violation.mismatch.expected, Some(json!(0)));
        assert_eq!(violation.mismatch.actual, Some(json!(1)));
    } else {
        assert!(result.violation.is_none(), "{revision}/{case}: {result:?}");
    }
}

#[test]
#[ignore = "builds both locked Fjall revisions around #346"]
fn size_reads_conflict_when_the_item_changes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for revision in ["before", "after"] {
        let target = root.join("target/fjall-version").join(revision);
        let status = Command::new(env!("CARGO"))
            .current_dir(root.join("benchmarks/oracles/fjall-version").join(revision))
            .args(["build", "--locked", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success());
        let binary = target
            .join("debug")
            .join(format!("fjall-version{}", std::env::consts::EXE_SUFFIX));
        for (case, initial, current) in [
            ("size", Some(3), 5),
            ("equal", Some(3), 3),
            ("get", Some(3), 5),
            ("missing", None, 5),
        ] {
            replay(&binary, revision, case, initial, current);
        }
    }
}
