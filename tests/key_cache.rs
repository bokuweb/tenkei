use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
};
use tenkei::campaign::{Checkpoint, History, Observation, verify_determinism};

fn build(name: &str, revision: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = Path::new(name).join(revision);
    let target = root.join("target").join(&fixture);
    let status = Command::new(env!("CARGO"))
        .current_dir(root.join("benchmarks/oracles").join(fixture))
        .args(["build", "--locked", "--target-dir"])
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success());
    target
        .join("debug")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn replay(binary: &Path, case: &str, expected: [Value; 3], stale: Option<Value>) {
    let history = History {
        id: case.into(),
        seed: None,
        commands: vec![json!("load"), json!("reuse"), json!("finish")],
    };
    let result = verify_determinism(
        "cache.last_write",
        &history,
        &|commands| {
            Ok(Some(
                expected
                    .iter()
                    .enumerate()
                    .map(|(step, value)| Checkpoint {
                        name: commands[step].as_str().unwrap().into(),
                        step,
                        expected: value.clone(),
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
            if let Some(actual) = &stale {
                assert_eq!(&rows[2], actual);
            }
            let mut rows = rows.into_iter();
            Ok(move |_: &Value| Ok(Observation::from(rows.next().unwrap())))
        },
    )
    .unwrap();
    if let Some(actual) = stale {
        let violation = result.violation.unwrap();
        assert_eq!(violation.checkpoint, "finish");
        assert_eq!(violation.mismatch.path, "/final");
        assert_eq!(violation.mismatch.actual.as_ref(), actual.get("final"));
    } else {
        assert!(result.violation.is_none(), "{case}: {result:?}");
    }
}

#[test]
#[ignore = "builds two locked quick_cache revisions"]
fn insert_invalidates_pending_load_even_when_overweight() {
    for revision in ["before", "after"] {
        let binary = build("cache-invalidation", revision);
        for (case, retained) in [("overweight", None), ("normal", Some(2))] {
            let stale = (revision == "before" && case == "overweight")
                .then(|| json!({"value":null,"final":7,"lateKey":"1","reader":7}));
            replay(
                &binary,
                case,
                [
                    json!({"value":null}),
                    json!({"value":null}),
                    json!({"value":retained,"final":retained,"lateKey":null,"reader":retained}),
                ],
                stale,
            );
        }
    }
}

#[test]
#[ignore = "builds the locked quick_cache application comparison"]
fn late_load_preserves_the_last_write() {
    let binary = build("key-cache", "");
    for (case, late_key) in [
        ("guard-insert", None),
        ("drop", None),
        ("naive", Some("1")),
        ("different-key", Some("2")),
    ] {
        let stale = (case == "naive").then(|| json!({"value":2,"final":0,"lateKey":"1"}));
        replay(
            &binary,
            case,
            [
                json!({"value":null}),
                json!({"value":1}),
                json!({"value":2,"final":2,"lateKey":late_key}),
            ],
            stale,
        );
    }
}
