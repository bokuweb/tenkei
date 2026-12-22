use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tenkei::campaign::{Checkpoint, History, Observation, verify_determinism};
use tenkei::verification::isolation::{Event, Kind, Violation, audit};

fn replay(binary: &Path, case: &str, expected_value: i64, release: Value) {
    let history = History {
        id: case.into(),
        seed: None,
        commands: vec![
            json!("create"),
            json!("delete"),
            json!("recreate"),
            json!("release"),
        ],
    };
    let expected = [json!(10), Value::Null, json!(20), json!(expected_value)];
    let stale = matches!(case, "revision-only" | "later-owner");
    let result = verify_determinism(
        "db.preserve_recreated_value",
        &history,
        &|commands| {
            Ok(Some(
                commands
                    .iter()
                    .enumerate()
                    .map(|(step, command)| Checkpoint {
                        name: command.as_str().unwrap().into(),
                        step,
                        expected: json!({"value": expected[step]}),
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
            assert_eq!(rows[3], release);
            let mut events = Vec::new();
            for (id, row) in rows.iter().enumerate() {
                events.push(Event::Start(id));
                for commit in row["commits"].as_array().unwrap() {
                    events.push(Event::Commit(
                        serde_json::from_value(commit.clone()).unwrap(),
                    ));
                }
                events.push(Event::End(id));
            }
            let violations = audit(&events).unwrap();
            if stale {
                assert_eq!(
                    violations,
                    [Violation {
                        index: 10,
                        kind: Kind::StaleWrite
                    }]
                );
            } else {
                assert!(violations.is_empty(), "{case}: {violations:?}");
            }
            let mut rows = rows.into_iter();
            Ok(move |_: &Value| {
                let row = rows.next().unwrap();
                Ok(Observation::from(json!({"value":row["value"]})))
            })
        },
    )
    .unwrap();
    if stale {
        let violation = result.violation.unwrap();
        assert_eq!(violation.checkpoint, "release");
        assert_eq!(violation.mismatch.path, "/value");
        assert_eq!(violation.mismatch.actual, Some(json!(11)));
    } else {
        assert!(result.violation.is_none(), "{case}: {result:?}");
    }
}

#[test]
#[ignore = "builds the locked rusqlite application comparison"]
fn stale_increment_must_not_overwrite_a_recreated_item() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = root.join("target/version-db");
    let status = Command::new(env!("CARGO"))
        .current_dir(root.join("benchmarks/oracles/version-db"))
        .args(["build", "--locked", "--target-dir"])
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success());
    let binary = target
        .join("debug")
        .join(format!("version-db{}", std::env::consts::EXE_SUFFIX));
    replay(
        &binary,
        "guarded",
        20,
        json!({"value":20,"commits":[],"attempts":[0]}),
    );
    replay(
        &binary,
        "retry",
        21,
        json!({
            "value":21, "attempts":[0,1],
            "commits":[{"owner":0,"key":"item","base":[2,1],"version":[2,2],"deleted":false}]
        }),
    );
    for (case, owner) in [("revision-only", 0), ("later-owner", 3)] {
        replay(
            &binary,
            case,
            20,
            json!({
                "value":11, "attempts":[1],
                "commits":[{"owner":owner,"key":"item","base":[1,1],"version":[2,2],"deleted":false}]
            }),
        );
    }
}
