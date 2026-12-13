#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;

const MANIFEST: &str = r#"
[package]
name = "gap-replay"
version = "0.0.0"
edition = "2024"
"#;

const SOURCE: &str = r#"
pub fn caught() -> bool { true }
pub fn missed() -> bool { false }

#[cfg(test)]
mod tests {
    #[test]
    fn checks_caught() {
        assert!(super::caught());
    }
}
"#;

fn workspace(root: &Path) {
    fs::write(root.join("Cargo.toml"), MANIFEST).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), SOURCE).unwrap();
    let lock = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "{}",
        String::from_utf8_lossy(&lock.stderr)
    );
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .arg("gap")
        .args(args)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("CARGO_TARGET_DIR")
        .current_dir(root)
        .output()
        .unwrap()
}

fn report(root: &Path, output: &str, result: Output, exit: i32) -> Value {
    assert_eq!(
        result.status.code(),
        Some(exit),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let published: Value =
        serde_json::from_slice(&fs::read(root.join(output).join("report.json")).unwrap()).unwrap();
    assert_eq!(published, report);
    report
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn rerunning_a_completed_report_checks_only_unchanged_gaps_in_its_workspace() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    workspace(root);
    let initial = report(
        root,
        "initial",
        run(root, &["--file", "src/lib.rs", "--output", "initial"]),
        1,
    );
    let findings = initial["findings"].as_array().unwrap();
    assert!(findings.iter().any(|finding| finding["status"] == "caught"));
    let survived: Vec<_> = findings
        .iter()
        .filter(|finding| finding["status"] == "survived")
        .collect();
    assert!(!survived.is_empty());
    assert_eq!(
        initial["rerun_selection"]["gaps"].as_array().unwrap().len(),
        survived.len()
    );
    assert_eq!(initial["rerun_selection"]["version"], 2);
    let initial_key = &initial["rerun_selection"]["gaps"][0]["anchor"]["key"];
    assert!(initial_key.as_str().unwrap().starts_with("rust-v1:"));
    let other_features = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "initial",
            "--no-default-features",
            "--output",
            "other-features",
        ],
    );
    assert_eq!(other_features.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&other_features.stderr).contains("same Cargo feature flags"));
    assert!(!root.join("other-features").exists());
    let other_package_scope = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "initial",
            "--package",
            "gap-replay",
            "--output",
            "other-package",
        ],
    );
    assert_eq!(other_package_scope.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&other_package_scope.stderr).contains("same Cargo package"));
    assert!(!root.join("other-package").exists());

    fs::create_dir(root.join("legacy")).unwrap();
    let mut legacy = initial.clone();
    let legacy_selection = legacy["rerun_selection"].as_object_mut().unwrap();
    legacy_selection.insert("version".into(), Value::from(1));
    legacy_selection.remove("features");
    for gap in legacy_selection["gaps"].as_array_mut().unwrap() {
        gap.as_object_mut().unwrap().remove("anchor");
    }
    fs::write(
        root.join("legacy/report.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let replayed_legacy = report(
        root,
        "replayed-legacy",
        run(
            root,
            &[
                "--file",
                "src/lib.rs",
                "--gaps-of",
                "legacy",
                "--output",
                "replayed-legacy",
            ],
        ),
        1,
    );
    assert_eq!(
        replayed_legacy["rerun_selection"]["gaps"][0]["anchor"]["key"],
        *initial_key,
    );

    let incomplete = root.join("truncated");
    fs::create_dir(&incomplete).unwrap();
    let mut truncated = initial.clone();
    truncated["rerun_selection"]["gaps"] = serde_json::json!([]);
    fs::write(
        incomplete.join("report.json"),
        serde_json::to_vec(&truncated).unwrap(),
    )
    .unwrap();
    let refused = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "truncated",
            "--output",
            "refused-truncation",
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("does not match the prior report's gaps")
    );
    assert!(!root.join("refused-truncation").exists());

    // A shifted source still selects the same gap, and uses the new test.
    let revised = format!(
        "// extra line above the candidates\n{}",
        SOURCE.replace(
            "assert!(super::caught());",
            "assert!(super::caught()); assert!(!super::missed());",
        ),
    );
    fs::write(root.join("src/lib.rs"), &revised).unwrap();
    let shifted_legacy = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "legacy",
            "--output",
            "shifted-legacy",
        ],
    );
    assert_eq!(shifted_legacy.status.code(), Some(2));
    assert!(!root.join("shifted-legacy").exists());
    let replayed = report(
        root,
        "replayed",
        run(
            root,
            &[
                "--file",
                "src/lib.rs",
                "--gaps-of",
                "initial",
                "--output",
                "replayed",
            ],
        ),
        0,
    );
    assert_eq!(
        replayed["rerun_of"],
        root.join("initial")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    let replayed_findings = replayed["findings"].as_array().unwrap();
    assert_eq!(replayed_findings.len(), survived.len());
    for (finding, previous) in replayed_findings.iter().zip(survived) {
        for field in ["file", "package", "genre", "replacement"] {
            assert_eq!(finding["mutant"][field], previous["mutant"][field]);
        }
        assert_eq!(
            finding["mutant"]["span"]["start"]["line"].as_u64().unwrap(),
            previous["mutant"]["span"]["start"]["line"]
                .as_u64()
                .unwrap()
                + 1,
        );
        assert_eq!(finding["status"], "caught");
    }

    fs::write(root.join("src/other.rs"), "pub fn other() -> bool { true }").unwrap();
    fs::write(root.join("src/lib.rs"), format!("{revised}\nmod other;\n")).unwrap();
    let outside = run(
        root,
        &[
            "--file",
            "src/other.rs",
            "--gaps-of",
            "initial",
            "--output",
            "outside",
        ],
    );
    assert_eq!(outside.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&outside.stderr).contains("outside current ownership"));
    assert!(!root.join("outside").exists());

    let changed = revised.replace("{ false }", "{ 0 > 1 }");
    fs::write(root.join("src/lib.rs"), changed).unwrap();
    let refused = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "initial",
            "--output",
            "changed",
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("changed its original source"));
    assert!(!root.join("changed").exists());

    let other = tempfile::tempdir().unwrap();
    workspace(other.path());
    let previous = root.join("initial");
    let refused = run(
        other.path(),
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            previous.to_str().unwrap(),
            "--output",
            "foreign",
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("belongs to Cargo workspace"));
    assert!(!other.path().join("foreign").exists());
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn rerun_refuses_to_reassign_an_ambiguous_anchor_after_a_source_edit() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    workspace(root);
    let source = r#"
pub fn calculate(first: u32, second: u32) -> (u32, u32) { (first + 1, second + 0) }

#[test]
fn checks_sum() {
    assert_eq!(calculate(3, 5), (4, 5));
}
"#;
    fs::write(root.join("src/lib.rs"), source).unwrap();
    let initial = report(
        root,
        "initial",
        run(root, &["--file", "src/lib.rs", "--output", "initial"]),
        1,
    );
    let repeated: Vec<_> = initial["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|gap| {
            gap["mutant"]["name"]
                .as_str()
                .unwrap()
                .contains("replace + with -")
        })
        .collect();
    assert_eq!(repeated.len(), 2);
    assert_eq!(repeated[0]["status"], "caught");
    assert_eq!(repeated[1]["status"], "survived");

    let mut corrupt = initial.clone();
    let formerly_caught = corrupt["findings"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|finding| finding["mutant"] == repeated[0]["mutant"])
        .unwrap();
    formerly_caught["status"] = "survived".into();
    let saved = corrupt["rerun_selection"]["gaps"].as_array_mut().unwrap();
    let formerly_survived = saved
        .iter_mut()
        .find(|gap| gap["mutant"] == repeated[1]["mutant"])
        .unwrap();
    formerly_survived["anchor"]["unique"] = true.into();
    let mut fake_gap = formerly_survived.clone();
    fake_gap["mutant"] = repeated[0]["mutant"].clone();
    saved.push(fake_gap);
    fs::create_dir(root.join("duplicate-key")).unwrap();
    fs::write(
        root.join("duplicate-key/report.json"),
        serde_json::to_vec(&corrupt).unwrap(),
    )
    .unwrap();
    let refused = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "duplicate-key",
            "--output",
            "refused-duplicate-key",
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("claims a repeated candidate key is unique")
    );
    assert!(!root.join("refused-duplicate-key").exists());

    let replayed = report(
        root,
        "replayed",
        run(
            root,
            &[
                "--file",
                "src/lib.rs",
                "--gaps-of",
                "initial",
                "--output",
                "replayed",
            ],
        ),
        1,
    );
    assert!(
        replayed["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["mutant"] == repeated[1]["mutant"])
    );
    assert!(
        replayed["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["mutant"] != repeated[0]["mutant"])
    );
    let anchor = replayed["rerun_selection"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gap| gap["mutant"] == repeated[1]["mutant"])
        .unwrap();
    assert_eq!(anchor["anchor"]["unique"], false);

    fs::write(
        root.join("src/lib.rs"),
        source.replace("first + 1", "first.wrapping_add(1)"),
    )
    .unwrap();
    let refused = run(
        root,
        &[
            "--file",
            "src/lib.rs",
            "--gaps-of",
            "replayed",
            "--output",
            "changed",
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("ambiguous stable key"));
    assert!(!root.join("changed").exists());
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn rerun_requires_the_same_law_policy_and_a_completed_baseline() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    workspace(root);
    fs::write(
        root.join("laws.json"),
        r#"{"laws":[{"id":"example.caught","statement":"returns true","authority":"unit example","limits":"one call","owns":["src/lib.rs#caught"]}]}"#,
    )
    .unwrap();
    let args = ["--manifest", "laws.json", "--law", "example.caught"];
    let strict = run(
        root,
        &[&args[..], &["--require-reproducible", "--output", "strict"]].concat(),
    );
    let checked = report(root, "strict", strict, 1);
    assert_eq!(checked["runner_status"], "passed");
    assert_eq!(
        checked["rerun_selection"]["gaps"].as_array().unwrap().len(),
        1
    );
    assert_eq!(checked["findings"][0]["status"], "caught");

    let wrong_policy = run(
        root,
        &[
            &args[..],
            &["--gaps-of", "strict", "--output", "wrong-policy"],
        ]
        .concat(),
    );
    assert_eq!(wrong_policy.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&wrong_policy.stderr)
            .contains("same law and reproducibility policy")
    );

    let strict_rerun = run(
        root,
        &[
            &args[..],
            &[
                "--require-reproducible",
                "--gaps-of",
                "strict",
                "--output",
                "strict-rerun",
            ],
        ]
        .concat(),
    );
    let replayed = report(root, "strict-rerun", strict_rerun, 1);
    assert_eq!(
        replayed["rerun_selection"]["gaps"],
        checked["rerun_selection"]["gaps"]
    );

    fs::write(
        root.join("src/lib.rs"),
        SOURCE.replace("assert!(super::caught());", "assert!(!super::caught());"),
    )
    .unwrap();
    let failure = run(root, &[&args[..], &["--output", "bad-baseline"]].concat());
    let failed = report(root, "bad-baseline", failure, 4);
    assert_eq!(failed["status"], "baseline_failed");
    assert!(failed.get("rerun_selection").is_none());

    let incomplete = run(
        root,
        &[
            &args[..],
            &["--gaps-of", "bad-baseline", "--output", "incomplete"],
        ]
        .concat(),
    );
    assert_eq!(incomplete.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&incomplete.stderr).contains("completed whole-run"));
}
