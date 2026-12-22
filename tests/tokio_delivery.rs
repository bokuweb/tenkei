use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tenkei::campaign::{Checkpoint, History, Observation, evaluate};

#[test]
#[ignore = "builds two locked Tokio releases for the OSS delivery comparison"]
fn closed_channel_delivery() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for release in ["before", "after"] {
        let target = root.join("target/tokio-delivery").join(release);
        let status = Command::new(env!("CARGO"))
            .current_dir(root.join("benchmarks/oracles/tokio-delivery").join(release))
            .args(["build", "--locked", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success());
        let binary = target
            .join("debug")
            .join(format!("tokio-delivery{}", std::env::consts::EXE_SUFFIX));
        for (case, expected, old) in [
            ("release", json!(1), json!(0)),
            ("release-control", json!(1), json!(1)),
            ("receive", json!("Empty"), json!("Disconnected")),
            (
                "receive-control",
                json!("Disconnected"),
                json!("Disconnected"),
            ),
        ] {
            let history = History {
                id: case.into(),
                seed: Some(42),
                commands: vec![json!(case)],
            };
            let result = evaluate(
                "tokio.closed-channel",
                &history,
                &|_| {
                    Ok(Some(vec![Checkpoint {
                        name: case.into(),
                        step: 0,
                        expected: expected.clone(),
                    }]))
                },
                &|| {
                    Ok(|command: &Value| {
                        let output = Command::new(&binary)
                            .arg(command.as_str().unwrap())
                            .output()
                            .unwrap();
                        assert!(
                            output.status.success(),
                            "{}",
                            String::from_utf8_lossy(&output.stderr)
                        );
                        let raw: Value = serde_json::from_slice(&output.stdout).unwrap();
                        assert_eq!(raw["ok"], raw["value"] == expected);
                        Ok(Observation::from(raw["value"].clone()))
                    })
                },
            )
            .unwrap();
            if release == "before" && old != expected {
                let violation = result.violation.unwrap();
                assert_eq!(violation.checkpoint, case);
                assert_eq!(violation.mismatch.actual, Some(old));
            } else {
                assert!(result.violation.is_none(), "{release}/{case}");
            }
        }
    }
}
