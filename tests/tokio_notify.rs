use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tenkei::campaign::{Checkpoint, History, Observation, evaluate};

#[test]
#[ignore = "builds two locked Tokio releases for the OSS Notify comparison"]
fn broadcast_preserves_the_next_permit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for release in ["before", "after"] {
        let target = root.join("target/tokio-notify").join(release);
        let status = Command::new(env!("CARGO"))
            .current_dir(root.join("benchmarks/oracles/tokio-notify").join(release))
            .args(["build", "--locked", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success());
        let binary = target
            .join("debug")
            .join(format!("tokio-notify{}", std::env::consts::EXE_SUFFIX));
        for case in ["poll", "enable", "drop", "registered"] {
            let history = History {
                id: case.into(),
                seed: Some(42),
                commands: vec![json!(case)],
            };
            let result = evaluate(
                "tokio.notify",
                &history,
                &|_| {
                    Ok(Some(vec![Checkpoint {
                        name: case.into(),
                        step: 0,
                        expected: json!(true),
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
                        assert_eq!(raw["ok"], raw["value"].as_bool().unwrap());
                        Ok(Observation::from(raw["value"].clone()))
                    })
                },
            )
            .unwrap();
            if release == "before" && matches!(case, "poll" | "enable") {
                let violation = result.violation.unwrap();
                assert_eq!(violation.checkpoint, case);
                assert_eq!(violation.mismatch.path, "");
                assert_eq!(violation.mismatch.actual, Some(json!(false)));
            } else {
                assert!(result.violation.is_none(), "{release}/{case}");
            }
        }
    }
}
