use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;

fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
    command
        .args(["gap", "--file", "src/lib.rs", "--file", "src/extra.rs"])
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("CARGO_TARGET_DIR")
        .current_dir(root);
    command
}

fn run(root: &Path, args: &[&str]) -> Output {
    command(root).args(args).output().unwrap()
}

fn report(root: &Path, output: &str, args: &[&str]) -> Value {
    let result = run(root, &[&["--output", output][..], args].concat());
    read_report(root, output, result)
}

fn read_report(root: &Path, output: &str, result: Output) -> Value {
    assert!(
        matches!(result.status.code(), Some(0 | 1)),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let saved: Value =
        serde_json::from_slice(&fs::read(root.join(output).join("report.json")).unwrap()).unwrap();
    assert_eq!(report, saved);
    report
}

fn selected_candidates(report: &Value) -> BTreeSet<&str> {
    let inventory = &report["candidate_inventory"];
    let selected: BTreeSet<_> = inventory["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["selected"] == true)
        .map(|candidate| candidate["id"].as_str().unwrap())
        .collect();
    assert_eq!(inventory["selected"], selected.len());
    assert_eq!(report["planned_mutants"], selected.len());
    let planned_names: BTreeSet<_> = inventory["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["selected"] == true)
        .map(|candidate| candidate["name"].as_str().unwrap())
        .collect();
    let actual_names: BTreeSet<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["mutant"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(actual_names, planned_names);
    selected
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn real_runner_selects_exact_candidates_and_samples_each_source_reproducibly() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"candidate-selection\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        r#"
pub mod extra;
pub fn response() -> Result<i32, i32> { Ok(2) }
pub fn missed() -> bool { false }
#[cfg(test)]
#[test]
fn response_is_two() {
    assert_eq!(response(), Ok(2));
    if std::env::var_os("VERIFY_CAMPAIGN_SEED").is_some() {
        assert_eq!(std::env::var("TENKEI_SELECTION_SEED").as_deref(), Ok("-19"));
    }
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/extra.rs"),
        "pub fn extra() -> bool { true }\npub fn dupe(input: i32) -> i32 { (input + 1) + 1 }\n",
    )
    .unwrap();

    let all = report(root, "full", &[]);
    let inventory = &all["candidate_inventory"];
    let candidates = inventory["candidates"].as_array().unwrap();
    assert_eq!(inventory["partial"], false);
    assert_eq!(inventory["total"], candidates.len());
    assert_eq!(selected_candidates(&all).len(), candidates.len());

    let with_comma = candidates
        .iter()
        .find(|candidate| {
            candidate["name"]
                .as_str()
                .unwrap()
                .contains("Result<i32, i32>")
        })
        .unwrap();
    let extra = candidates
        .iter()
        .find(|candidate| {
            candidate["name"]
                .as_str()
                .unwrap()
                .contains("replace extra")
        })
        .unwrap();
    let extra_id = extra["id"].as_str().unwrap();
    let comma_id = with_comma["id"].as_str().unwrap();
    let exact = report(
        root,
        "exact",
        &[
            "--only",
            with_comma["name"].as_str().unwrap(),
            "--only",
            extra["key"].as_str().unwrap(),
        ],
    );
    assert_eq!(exact["candidate_inventory"]["partial"], true);
    assert_eq!(exact["candidate_inventory"]["total"], candidates.len());
    assert_eq!(
        selected_candidates(&exact),
        BTreeSet::from([comma_id, extra_id])
    );

    let report_with_ids = report(root, "ids", &["--only", &format!("{comma_id},{extra_id}")]);
    assert_eq!(
        selected_candidates(&report_with_ids),
        selected_candidates(&exact)
    );

    let union = report(root, "union", &["--gaps-of", "full", "--only", comma_id]);
    let prior_survivors = all["rerun_selection"]["gaps"].as_array().unwrap();
    assert!(!prior_survivors.is_empty());
    assert_eq!(selected_candidates(&union).len(), prior_survivors.len() + 1);
    assert!(selected_candidates(&union).contains(comma_id));

    let sampled = report(root, "sampled", &["--sample", "1", "--sample-seed", "30"]);
    let repeat = report(root, "repeat", &["--sample", "1", "--sample-seed", "30"]);
    assert_eq!(
        sampled["candidate_inventory"]["sampling"],
        serde_json::json!({"per_file": 1, "seed": 30})
    );
    let selected = selected_candidates(&sampled);
    assert_eq!(selected_candidates(&repeat), selected);
    assert_eq!(selected.len(), 2);
    assert!(selected.iter().any(|id| id.starts_with("src/lib.rs:")));
    assert!(selected.iter().any(|id| id.starts_with("src/extra.rs:")));

    let seeded = command(root)
        .args([
            "--output",
            "campaign",
            "--only",
            comma_id,
            "--seed",
            "-19",
            "--env-prefix",
            "TENKEI_SELECTION",
        ])
        .env("VERIFY_CAMPAIGN_SEED", "1")
        .output()
        .unwrap();
    assert_eq!(read_report(root, "campaign", seeded)["baseline"], "passed");

    let ambiguous = candidates
        .iter()
        .find(|candidate| {
            candidates
                .iter()
                .filter(|other| other["key"] == candidate["key"])
                .count()
                > 1
        })
        .unwrap();
    let refused = run(
        root,
        &[
            "--output",
            "ambiguous",
            "--only",
            ambiguous["key"].as_str().unwrap(),
        ],
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("ambiguous --only candidate"));
    assert!(!root.join("ambiguous").exists());

    let unknown = run(root, &["--output", "unknown", "--only", "does-not-exist"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("not found within current ownership")
    );
    assert!(!root.join("unknown").exists());
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn git_diff_limits_a_real_run_to_mutants_on_changed_lines() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"candidate-diff\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let library = r#"pub mod extra;

pub fn unchanged() -> bool { true }
pub fn changed() -> bool { true }

#[cfg(test)]
#[test]
fn checks_the_new_behavior() { assert!(!changed()); }
"#;
    fs::write(root.join("src/lib.rs"), library).unwrap();
    fs::write(
        root.join("src/extra.rs"),
        "// obsolete comment\npub fn extra() -> bool { true }\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "--quiet"]);
    git(&["add", "Cargo.toml", "src"]);
    git(&[
        "-c",
        "user.name=Tenkei Test",
        "-c",
        "user.email=tenkei-test@example.org",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=",
        "commit",
        "--quiet",
        "-m",
        "initial sources",
    ]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(
        root.join("src/lib.rs"),
        library.replace(
            "pub fn changed() -> bool { true }",
            "pub fn changed() -> bool { false }",
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/extra.rs"),
        "pub fn extra() -> bool { true }\n",
    )
    .unwrap();

    let diff = command(root)
        .args(["--output", "diff", "--diff-base", "HEAD"])
        .env("GIT_DIFF_OPTS", "--unified=3")
        .output()
        .unwrap();
    let diff = read_report(root, "diff", diff);
    let inventory = &diff["candidate_inventory"];
    assert_eq!(inventory["diff_base"], base.trim());
    assert_eq!(inventory["partial"], true);
    let selected = selected_candidates(&diff);
    assert!(!selected.is_empty());
    let candidates = inventory["candidates"].as_array().unwrap();
    assert!(candidates.len() > selected.len());
    assert!(
        candidates
            .iter()
            .filter(|candidate| candidate["selected"] == true)
            .all(|candidate| {
                candidate["name"]
                    .as_str()
                    .unwrap()
                    .contains("replace changed")
            })
    );
    let extra = candidates
        .iter()
        .find(|candidate| {
            candidate["name"]
                .as_str()
                .unwrap()
                .contains("replace extra")
        })
        .unwrap();
    let none = run(
        root,
        &[
            "--output",
            "none",
            "--diff-base",
            "HEAD",
            "--only",
            extra["id"].as_str().unwrap(),
        ],
    );
    assert_eq!(none.status.code(), Some(5));
    let none: Value = serde_json::from_slice(&none.stdout).unwrap();
    assert!(selected_candidates(&none).is_empty());

    let missing = run(
        root,
        &["--output", "invalid", "--diff-base", "missing-base"],
    );
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("resolve --diff-base"));
    assert!(!root.join("invalid").exists());
}
