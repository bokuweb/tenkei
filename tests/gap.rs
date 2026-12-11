#![cfg(unix)]

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "tenkei-gap-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mutant(file: &str, line: usize) -> Value {
    json!({
        "file": file,
        "package": "demo",
        "name": format!("change line {line}"),
        "span": { "start": {"line": line, "column": 1}, "end": {"line": line, "column": 2} },
        "replacement": "true",
        "genre": "FnValue",
    })
}

fn baseline(summary: &str) -> Value {
    json!({ "scenario": "Baseline", "summary": summary, "log_path": "log/baseline.log" })
}

fn outcome(mutant: &Value, summary: &str) -> Value {
    json!({
        "scenario": { "Mutant": mutant },
        "summary": summary,
        "log_path": "log/change.log",
        "diff_path": "diff/change.diff",
    })
}

fn run_fixture(mutants: &[Value], outcomes: &[Value], exit: i32) -> Output {
    let temp = TestDir::new();
    let cargo = temp.0.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
test "$1" = mutants
test "$2" = --no-config
test "$3" = --output
test -d "$4"
test "$5" = --file=src/lib.rs
test "$6" = --file=src/model.rs
test "$#" = 6
mkdir -p "$4/mutants.out/log"
printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"example.state","checkpoint":"saved","path":"/status"}' > "$4/mutants.out/log/change.log"
cp "$TENKEI_GAP_FIXTURE/mutants.json" "$4/mutants.out/"
cp "$TENKEI_GAP_FIXTURE/outcomes.json" "$4/mutants.out/"
exit "$TENKEI_GAP_EXIT"
"#,
    )
    .unwrap();
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        temp.0.join("mutants.json"),
        serde_json::to_vec(mutants).unwrap(),
    )
    .unwrap();
    fs::write(
        temp.0.join("outcomes.json"),
        serde_json::to_vec(&json!({ "cargo_mutants_version": "27.1.0", "outcomes": outcomes }))
            .unwrap(),
    )
    .unwrap();
    let path = env::join_paths(
        std::iter::once(temp.0.clone())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--file",
            "src/lib.rs",
            "--file",
            "src/model.rs",
            "--output",
        ])
        .arg(temp.0.join("artifacts"))
        .env("PATH", path)
        .env("TENKEI_GAP_FIXTURE", &temp.0)
        .env("TENKEI_GAP_EXIT", exit.to_string())
        .output()
        .unwrap()
}

fn report(output: Output, exit: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn gap_preserves_survivors_and_caught_mutants_alongside_timeouts_and_unviable_mutants() {
    let mutants = [
        mutant("src/lib.rs", 8),
        mutant("src/lib.rs", 11),
        mutant("src/model.rs", 4),
        mutant("src/model.rs", 9),
    ];
    let result = run_fixture(
        &mutants,
        &[
            baseline("Success"),
            outcome(&mutants[3], "Timeout"),
            outcome(&mutants[0], "CaughtMutant"),
            outcome(&mutants[2], "Unviable"),
            outcome(&mutants[1], "MissedMutant"),
        ],
        3,
    );
    let report = report(result, 3);
    assert_eq!(report["status"], "timeout");
    assert_eq!(report["baseline"], "passed");
    assert_eq!(report["planned_mutants"], 4);
    let statuses: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["caught", "survived", "unviable", "timeout"]);
    assert_eq!(
        report["findings"][0]["evidence"],
        json!([{ "law": "example.state", "checkpoint": "saved", "path": "/status" }]),
    );
    assert_eq!(report["findings"][1]["evidence"], json!([]));
}

#[test]
fn gap_distinguishes_baseline_failure_and_absence_of_usable_mutants() {
    let mutant = mutant("src/lib.rs", 3);
    let result = run_fixture(std::slice::from_ref(&mutant), &[baseline("Failure")], 4);
    let failed = report(result, 4);
    assert_eq!(failed["status"], "baseline_failed");
    assert_eq!(failed["baseline"], "failed");
    assert_eq!(failed["findings"], json!([]));

    let result = run_fixture(
        std::slice::from_ref(&mutant),
        &[baseline("Success"), outcome(&mutant, "Unviable")],
        0,
    );
    assert_eq!(report(result, 5)["status"], "no_viable_mutants");
    assert_eq!(report(run_fixture(&[], &[], 0), 5)["status"], "no_mutants");
}

#[test]
fn gap_rejects_unowned_incomplete_and_infrastructure_results() {
    let owned = mutant("src/lib.rs", 3);
    let unowned = mutant("src/other.rs", 3);
    for (result, message) in [
        (
            run_fixture(&[unowned], &[], 0),
            "outside the declared ownership",
        ),
        (
            run_fixture(&[owned], &[baseline("Success")], 0),
            "do not cover the planned mutants",
        ),
        (run_fixture(&[], &[], 70), "cargo mutants failed to run"),
    ] {
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains(message));
        assert!(result.stdout.is_empty());
    }
}

struct CacheFixture {
    temp: TestDir,
    repo: PathBuf,
    cache: PathBuf,
    inputs: PathBuf,
    path: std::ffi::OsString,
}

impl CacheFixture {
    fn new() -> Self {
        let temp = TestDir::new();
        let repo = temp.0.join("repo");
        let setup = temp.0.join("setup");
        let cache = temp.0.join("cache");
        let inputs = temp.0.join("inputs");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir(&setup).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        fs::write(repo.join("src/lib.rs"), "fn example() {}\n").unwrap();
        fs::write(repo.join("Cargo.lock"), "version = 4\n").unwrap();
        fs::write(&inputs, "fixture version one").unwrap();
        let fake = setup.join("cargo");
        fs::write(
            &fake,
            r#"#!/bin/sh
set -eu
case "$*" in
  "--version --verbose"|"mutants --version") printf '%s\n' "tool version 27.1.0"; exit 0;;
esac
test "$1" = mutants
test "$2" = --no-config
test "$3" = --output
test "$5" = --file=src/lib.rs
printf '%s\n' 'ran' >> "$SETUP/runs"
mkdir -p "$4/mutants.out/log"
printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"example.state","checkpoint":"saved","path":"/status"}' > "$4/mutants.out/log/change.log"
cp "$SETUP/mutants.json" "$4/mutants.out/"
cp "$SETUP/outcomes.json" "$4/mutants.out/"
if [ -f "$SETUP/change-input" ]; then cp "$SETUP/change-input" src/lib.rs; fi
exit "$(cat "$SETUP/exit")"
"#,
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let rustc = setup.join("rustc");
        fs::write(
            &rustc,
            "#!/bin/sh\nprintf '%s\\n' 'rustc fixture version'\n",
        )
        .unwrap();
        fs::set_permissions(rustc, fs::Permissions::from_mode(0o755)).unwrap();
        let path = env::join_paths(
            std::iter::once(setup)
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        let fixture = Self {
            temp,
            repo,
            cache,
            inputs,
            path,
        };
        fixture.change_outcome("CaughtMutant", 0);
        fixture
    }

    fn change_outcome(&self, status: &str, exit: i32) {
        let setup = self.temp.0.join("setup");
        let owned = mutant("src/lib.rs", 8);
        fs::write(setup.join("mutants.json"), json!([owned]).to_string()).unwrap();
        fs::write(
            setup.join("outcomes.json"),
            json!({
                "cargo_mutants_version": "27.1.0",
                "outcomes": [baseline("Success"), outcome(&owned, status)]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(setup.join("exit"), exit.to_string()).unwrap();
    }

    fn run(&self, output: &str, variable: &str, audit: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
        command
            .current_dir(&self.repo)
            .args(["gap", "--file", "src/lib.rs", "--cache"])
            .arg(&self.cache)
            .arg("--cache-input")
            .arg(&self.inputs)
            .arg("--output")
            .arg(self.temp.0.join(output))
            .env("PATH", &self.path)
            .env("SETUP", self.temp.0.join("setup"))
            .env("TENKEI_FIXED_INPUT", variable);
        if audit {
            command.arg("--audit-reuse");
        }
        command.output().unwrap()
    }

    fn runs(&self) -> usize {
        fs::read_to_string(self.temp.0.join("setup/runs"))
            .unwrap()
            .lines()
            .count()
    }
}

#[test]
fn native_gap_reuses_and_audits_complete_evidence() {
    let fixture = CacheFixture::new();
    let first = report(fixture.run("first", "same", false), 0);
    let hit = report(fixture.run("second", "same", false), 0);
    assert_eq!(first["cache"], "miss");
    assert_eq!(hit["cache"], "hit");
    assert_eq!(first["report_dir"], hit["report_dir"]);
    assert_eq!(fixture.runs(), 1);

    let audited = report(fixture.run("audit", "same", true), 0);
    assert_eq!(audited["cache"], "audited");
    assert_eq!(audited["cached_report_dir"], first["report_dir"]);
    assert_ne!(audited["report_dir"], first["report_dir"]);
    assert_eq!(fixture.runs(), 2);

    fixture.change_outcome("MissedMutant", 2);
    let result = fixture.run("drift", "same", true);
    assert!(String::from_utf8_lossy(&result.stderr).contains("different outcomes"));
    let drift = report(result, 2);
    assert_eq!(drift["cache"], "audit_mismatch");
    assert_eq!(drift["findings"][0]["status"], "survived");
    assert_eq!(drift["cached_report_dir"], first["report_dir"]);
    let after = report(fixture.run("after-drift", "same", false), 1);
    assert_eq!(after["cache"], "quarantined");
    assert_ne!(after["report_dir"], first["report_dir"]);
    assert_eq!(fixture.runs(), 4);
}

#[test]
fn native_gap_cache_invalidates_sources_environment_and_explicit_inputs() {
    let fixture = CacheFixture::new();
    assert_eq!(
        report(fixture.run("first", "v1", false), 0)["cache"],
        "miss"
    );
    fs::write(fixture.repo.join("src/lib.rs"), "fn example() { 1; }\n").unwrap();
    assert_eq!(
        report(fixture.run("source", "v1", false), 0)["cache"],
        "miss"
    );
    assert_eq!(report(fixture.run("env", "v2", false), 0)["cache"], "miss");
    fs::write(&fixture.inputs, "fixture version two").unwrap();
    assert_eq!(
        report(fixture.run("input", "v2", false), 0)["cache"],
        "miss"
    );
    assert_eq!(report(fixture.run("hit", "v2", false), 0)["cache"], "hit");
    assert_eq!(fixture.runs(), 4);
    assert!(fs::read_dir(&fixture.cache).unwrap().all(|entry| {
        let path = entry.unwrap().path();
        let contents = fs::read_to_string(path).unwrap();
        !contents.contains("fixture version two") && !contents.contains("TENKEI_FIXED_INPUT")
    }));
}

#[test]
fn native_gap_cache_treats_corrupt_records_and_artifacts_as_misses() {
    let fixture = CacheFixture::new();
    let first = report(fixture.run("first", "same", false), 0);
    let entry = fs::read_dir(&fixture.cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&entry, "{ interrupted").unwrap();
    let refreshed = report(fixture.run("corrupt", "same", false), 0);
    assert_eq!(refreshed["cache"], "miss");
    assert_ne!(refreshed["report_dir"], first["report_dir"]);

    fs::write(
        PathBuf::from(refreshed["report_dir"].as_str().unwrap()).join("log/change.log"),
        "changed after the run",
    )
    .unwrap();
    assert_eq!(
        report(fixture.run("artifact", "same", false), 0)["cache"],
        "miss"
    );
    assert_eq!(fixture.runs(), 3);
}

#[test]
fn native_gap_cache_does_not_publish_timeouts_or_results_under_changing_inputs() {
    let fixture = CacheFixture::new();
    fixture.change_outcome("Timeout", 3);
    let timed = report(fixture.run("timed", "same", false), 3);
    assert_eq!(timed["cache"], "miss");
    assert_eq!(fs::read_dir(&fixture.cache).unwrap().count(), 0);

    fixture.change_outcome("CaughtMutant", 0);
    let change = fixture.temp.0.join("setup/change-input");
    fs::write(&change, "fn changed_during_run() {}\n").unwrap();
    let changed = report(fixture.run("changed", "same", false), 0);
    assert_eq!(changed["cache"], "miss");
    assert_eq!(fs::read_dir(&fixture.cache).unwrap().count(), 0);
    fs::remove_file(change).unwrap();
    assert_eq!(
        report(fixture.run("stable", "same", false), 0)["cache"],
        "miss"
    );
    assert_eq!(
        report(fixture.run("stable-hit", "same", false), 0)["cache"],
        "hit"
    );
    assert_eq!(fixture.runs(), 3);
}
