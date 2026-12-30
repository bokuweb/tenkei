#![cfg(unix)]

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};
use tenkei::{
    evidence::{EvidenceKind, LawEvidence, RoutedLawEvidence},
    registry::HistoryRoute,
};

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
test "$3" = --cargo-arg=--target-dir=target
shift
test "$3" = --output
test "$RUST_TEST_NOCAPTURE" = 1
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
        fs::write(
            setup.join("laws.json"),
            json!({"laws": [{
                "id": "example.state", "statement": "Save is visible", "authority": "test",
                "limits": "fixture", "owns": ["src/lib.rs"]
            }]})
            .to_string(),
        )
        .unwrap();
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
test "$3" = --cargo-arg=--target-dir=target
shift
test "$3" = --output
test "$RUST_TEST_NOCAPTURE" = 1
test "$5" = --file=src/lib.rs
printf '%s\n' 'ran' >> "$SETUP/runs"
mkdir -p "$4/mutants.out/log"
printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"example.state","checkpoint":"saved","path":"/status"}' > "$4/mutants.out/log/change.log"
printf '%s\n' baseline > "$4/mutants.out/log/baseline.log"
if [ -f "$SETUP/routed" ]; then cat "$SETUP/routed" >> "$4/mutants.out/log/change.log"; fi
if [ -f "$SETUP/baseline-route" ]; then cat "$SETUP/baseline-route" >> "$4/mutants.out/log/baseline.log"; fi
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

struct MutantCacheFixture(CacheFixture);

impl MutantCacheFixture {
    fn new() -> Self {
        let fixture = CacheFixture::new();
        let setup = fixture.temp.0.join("setup");
        fs::write(fixture.repo.join("src/model.rs"), "fn model() {}\n").unwrap();
        for (line, file) in [
            (1, "src/lib.rs"),
            (2, "src/lib.rs"),
            (3, "src/model.rs"),
            (4, "src/model.rs"),
        ] {
            let item = mutant(file, line);
            fs::write(setup.join(format!("mutant-{line}")), item.to_string()).unwrap();
            for (suffix, status) in [("caught", "CaughtMutant"), ("missed", "MissedMutant")] {
                let mut result = outcome(&item, status);
                result["log_path"] = format!("log/{line}.log").into();
                result["diff_path"] = format!("diff/{line}.diff").into();
                fs::write(setup.join(format!("{suffix}-{line}")), result.to_string()).unwrap();
            }
        }
        fs::write(setup.join("baseline-pass"), baseline("Success").to_string()).unwrap();
        fs::write(setup.join("baseline-fail"), baseline("Failure").to_string()).unwrap();
        fs::write(
            setup.join("cargo"),
            r#"#!/bin/sh
set -eu
case "$*" in
  "--version --verbose"|"mutants --version") printf '%s\n' 'tool version 27.1.0'; exit 0;;
  "metadata --no-deps --format-version 1")
    printf '{"workspace_root":"%s","packages":[{"manifest_path":"%s/Cargo.toml","targets":[{"kind":["lib"],"src_path":"%s/src/lib.rs"}]}]}\n' "$PWD" "$PWD" "$PWD"
    exit 0;;
esac
test "$1" = mutants
test "$2" = --no-config
shift 2
files= filters= dir= list= workspace= mode= locked=
for arg; do
  case "$arg" in
    --list) list=yes;;
    --json|--output) ;;
    --workspace) workspace=yes;;
    --file=*) files="$files ${arg#--file=}";;
    --re=*) filters="$filters
${arg#--re=}";;
    --test-workspace=false) ;;
    --cargo-arg=--workspace) mode=yes;;
    --cargo-arg=--locked) locked=yes;;
    --cargo-arg=--target-dir=target) ;;
    *) dir="$arg";;
  esac
done
find_selected() {
  for line in 1 2 3 4; do
    case "$line" in 1|2) file=src/lib.rs;; *) file=src/model.rs;; esac
    case " $files " in *" $file "*) ;; *) continue;; esac
    if [ -n "$filters" ] && ! printf '%s\n' "change line $line" | grep -E -q -- "${filters#?}"; then
      continue
    fi
    printf '%s\n' "$line"
  done
}
print_selected() {
  printf '['
  sep=
  for line in $1; do
    printf '%s' "$sep"
    cat "$SETUP/mutant-$line"
    sep=,
  done
  printf ']\n'
}
selected="$(find_selected | xargs)"
if [ "$list" = yes ]; then
  print_selected "$selected"
  exit 0
fi
if [ "$workspace" = yes ]; then test "$mode" = yes; test "$locked" = yes; fi
test "$RUST_TEST_NOCAPTURE" = 1
printf '%s\n' "$selected" >> "$SETUP/runs"
if [ -e "$SETUP/wrong-plan" ]; then selected='1'; fi
root="$dir/mutants.out"
mkdir -p "$root/log" "$root/diff"
print_selected "$selected" > "$root/mutants.json"
printf '%s\n' baseline > "$root/log/baseline.log"
if [ -f "$SETUP/baseline-route" ]; then cat "$SETUP/baseline-route" >> "$root/log/baseline.log"; fi
printf '%s' '{"cargo_mutants_version":"27.1.0","outcomes":[' > "$root/outcomes.json"
if [ -e "$SETUP/fail" ]; then
  cat "$SETUP/baseline-fail" >> "$root/outcomes.json"
  printf ']}' >> "$root/outcomes.json"
  exit 4
fi
cat "$SETUP/baseline-pass" >> "$root/outcomes.json"
code=0
for line in $selected; do
  printf ',' >> "$root/outcomes.json"
  if [ -e "$SETUP/miss-$line" ]; then
    cat "$SETUP/missed-$line" >> "$root/outcomes.json"
    code=2
  else
    cat "$SETUP/caught-$line" >> "$root/outcomes.json"
  fi
  printf 'log %s\n' "$line" > "$root/log/$line.log"
  if [ -f "$SETUP/route-$line" ]; then cat "$SETUP/route-$line" >> "$root/log/$line.log"; fi
  printf 'diff %s\n' "$line" > "$root/diff/$line.diff"
done
printf ']}' >> "$root/outcomes.json"
exit "$code"
"#,
        )
        .unwrap();
        Self(fixture)
    }

    fn run(&self, output: &str, both_files: bool, args: &[&str]) -> Output {
        let fixture = &self.0;
        let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
        command
            .current_dir(&fixture.repo)
            .args([
                "gap",
                "--file",
                "src/lib.rs",
                "--cache-mode",
                "mutant",
                "--cache",
            ])
            .arg(&fixture.cache)
            .arg("--cache-input")
            .arg(&fixture.inputs)
            .arg("--output")
            .arg(fixture.temp.0.join(output))
            .env("PATH", &fixture.path)
            .env("SETUP", fixture.temp.0.join("setup"));
        if both_files {
            command.args(["--file", "src/model.rs"]);
        }
        command.args(args).output().unwrap()
    }

    fn runs(&self) -> Vec<String> {
        fs::read_to_string(self.0.temp.0.join("setup/runs"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn mode(&self, file: &str) -> PathBuf {
        let path = self.0.temp.0.join("setup").join(file);
        fs::write(&path, "").unwrap();
        path
    }
}

#[test]
fn native_mutant_cache_reuses_ownership_overlap_and_repairs_only_bad_evidence() {
    let fixture = MutantCacheFixture::new();
    let first = report(fixture.run("first", false, &[]), 0);
    assert_eq!(first["mutant_cache"]["executed"], 2);
    let mixed = report(fixture.run("mixed", true, &[]), 0);
    assert_eq!(mixed["mutant_cache"]["hits"], 2);
    assert_eq!(mixed["mutant_cache"]["misses"], 2);
    assert_eq!(mixed["mutant_cache"]["executed"], 2);
    assert_eq!(mixed["mutant_cache"]["reused"], 2);
    assert_eq!(fixture.runs(), ["1 2", "3 4"]);
    assert_eq!(mixed["findings"][0]["report_dir"], first["report_dir"]);
    assert_eq!(mixed["findings"][2]["report_dir"], mixed["report_dir"]);

    let first_run = PathBuf::from(first["report_dir"].as_str().unwrap());
    fs::write(first_run.join("log/1.log"), "corrupt log").unwrap();
    fs::remove_file(PathBuf::from(mixed["report_dir"].as_str().unwrap()).join("diff/3.diff"))
        .unwrap();
    let repaired = report(fixture.run("repair", true, &[]), 0);
    assert_eq!(repaired["mutant_cache"]["reused"], 2);
    assert_eq!(repaired["mutant_cache"]["executed"], 2);
    assert_eq!(fixture.runs(), ["1 2", "3 4", "1 3"]);
    let hit = report(fixture.run("hit", true, &[]), 0);
    assert_eq!(hit["mutant_cache"]["reused"], 4);
    assert_eq!(fixture.runs(), ["1 2", "3 4", "1 3"]);
    assert!(fixture.0.temp.0.join("hit/report.json").is_file());

    fs::write(&fixture.0.inputs, "new explicit build input").unwrap();
    let invalidated = report(fixture.run("invalidated", true, &[]), 0);
    assert_eq!(invalidated["mutant_cache"]["hits"], 0);
    assert_eq!(fixture.runs(), ["1 2", "3 4", "1 3", "1 2 3 4"]);
}

#[test]
fn native_mutant_cache_samples_optional_audits_and_quarantines_only_disagreement() {
    let fixture = MutantCacheFixture::new();
    let first = report(fixture.run("first", true, &[]), 0);
    let args = &["--audit-sample", "25", "--audit-seed", "19"];
    let audit = report(fixture.run("audit", true, args), 0);
    let again = report(fixture.run("audit-again", true, args), 0);
    assert_eq!(audit["mutant_cache"]["executed"], 1);
    assert_eq!(audit["mutant_cache"]["reused"], 3);
    let audit = &audit["mutant_cache"]["audits"][0];
    assert_eq!(audit["outcome"], "matched");
    assert_eq!(
        audit["mutant"],
        again["mutant_cache"]["audits"][0]["mutant"]
    );
    assert_eq!(audit["cached_report_dir"], first["report_dir"]);
    assert!(PathBuf::from(audit["audit_report_dir"].as_str().unwrap()).is_dir());

    let line = audit["mutant"]["span"]["start"]["line"].as_u64().unwrap();
    fixture.mode(&format!("miss-{line}"));
    let drift = report(fixture.run("audit-drift", true, args), 2);
    assert_eq!(drift["mutant_cache"]["audits"][0]["outcome"], "mismatch");
    let after = report(fixture.run("after-drift", true, &[]), 1);
    assert_eq!(after["mutant_cache"]["quarantined"], 1);
    assert_eq!(after["mutant_cache"]["reused"], 3);
    assert_eq!(after["mutant_cache"]["executed"], 1);
    assert_eq!(
        fixture.runs(),
        [
            "1 2 3 4".to_owned(),
            line.to_string(),
            line.to_string(),
            line.to_string(),
            line.to_string()
        ]
    );
}

#[test]
fn native_mutant_cache_keeps_baseline_and_plan_failures_out_of_reused_evidence() {
    let fixture = MutantCacheFixture::new();
    report(fixture.run("first", false, &[]), 0);
    let fail = fixture.mode("fail");
    let failed = report(fixture.run("failed", true, &[]), 4);
    assert_eq!(failed["status"], "baseline_failed");
    assert_eq!(failed["planned_mutants"], 4);
    assert_eq!(failed["findings"], json!([]));
    assert_eq!(failed["mutant_cache"]["executed"], 0);
    assert_eq!(failed["mutant_cache"]["reused"], 0);
    fs::remove_file(fail).unwrap();

    fixture.mode("wrong-plan");
    let bad = fixture.run("wrong-plan", true, &[]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("planned a different set"));
    assert!(bad.stdout.is_empty());
    let cached = report(fixture.run("kept", false, &[]), 0);
    assert_eq!(cached["mutant_cache"]["reused"], 2);
}

fn run_owned(fixture: &CacheFixture, output: &str, mode: &str, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .current_dir(&fixture.repo)
        .args(["gap", "--manifest"])
        .arg(fixture.temp.0.join("setup/laws.json"))
        .args(["--law", "example.state", "--cache-mode", mode, "--cache"])
        .arg(&fixture.cache)
        .arg("--output")
        .arg(fixture.temp.0.join(output))
        .env("PATH", &fixture.path)
        .env("SETUP", fixture.temp.0.join("setup"))
        .args(flags)
        .output()
        .unwrap()
}

fn function_scope_fixture() -> MutantCacheFixture {
    let fixture = MutantCacheFixture::new();
    let source = "mod todo { struct Store; impl Store { fn save() -> u32 { /* 保存 */ 1 } fn save_more() -> u32 { 2 } fn empty() {} } }";
    fs::write(fixture.0.repo.join("src/lib.rs"), source).unwrap();
    let setup = fixture.0.temp.0.join("setup");
    for (identifier, pattern) in [(1, "1 }"), (2, "2 }")] {
        let offset = source.find(pattern).unwrap();
        let column = source[..offset].chars().count() + 1;
        let mut item = mutant("src/lib.rs", identifier);
        item["span"] = json!({
            "start": {"line": 1, "column": column},
            "end": {"line": 1, "column": column + 1}
        });
        fs::write(setup.join(format!("mutant-{identifier}")), item.to_string()).unwrap();
        let mut result = outcome(&item, "CaughtMutant");
        result["log_path"] = format!("log/{identifier}.log").into();
        result["diff_path"] = format!("diff/{identifier}.diff").into();
        fs::write(
            setup.join(format!("caught-{identifier}")),
            result.to_string(),
        )
        .unwrap();
    }
    fixture
}

fn set_ownership(fixture: &MutantCacheFixture, selectors: &[&str]) {
    let manifest = fixture.0.temp.0.join("setup/laws.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    registry["laws"][0]["owns"] = json!(selectors);
    fs::write(manifest, registry.to_string()).unwrap();
}

#[test]
fn symbol_ownership_filters_same_line_mutants_and_separates_whole_report_cache() {
    let fixture = function_scope_fixture();
    set_ownership(&fixture, &["src/lib.rs#todo::Store::save"]);
    let first = report(run_owned(&fixture.0, "first-symbol", "whole", &[]), 0);
    assert_eq!(first["planned_mutants"], 1);
    assert_eq!(first["findings"][0]["mutant"]["name"], "change line 1");
    assert_eq!(fixture.runs(), ["1"]);

    set_ownership(&fixture, &["src/lib.rs#todo.Store.save_more"]);
    let second = report(run_owned(&fixture.0, "second-symbol", "whole", &[]), 0);
    assert_eq!(second["cache"], "miss");
    assert_eq!(second["planned_mutants"], 1);
    assert_eq!(second["findings"][0]["mutant"]["name"], "change line 2");

    set_ownership(&fixture, &["src/lib.rs#todo::Store::save"]);
    let hit = report(run_owned(&fixture.0, "same-symbol", "whole", &[]), 0);
    assert_eq!(hit["cache"], "hit");
    assert_eq!(fixture.runs(), ["1", "2"]);
}

#[test]
fn narrower_mutation_scope_uses_the_same_per_mutant_cache() {
    let fixture = function_scope_fixture();
    set_ownership(&fixture, &["src/lib.rs#todo::Store::save"]);
    let first = report(run_owned(&fixture.0, "first-symbol", "mutant", &[]), 0);
    assert_eq!(first["mutant_cache"]["executed"], 1);
    assert_eq!(fixture.runs(), ["1"]);

    set_ownership(&fixture, &["src/lib.rs"]);
    let broad = report(run_owned(&fixture.0, "whole-file", "mutant", &[]), 0);
    assert_eq!(broad["planned_mutants"], 2);
    assert_eq!(broad["mutant_cache"]["reused"], 1);
    assert_eq!(broad["mutant_cache"]["executed"], 1);
    assert_eq!(fixture.runs(), ["1", "2"]);
}

#[test]
fn invalid_owned_functions_stop_before_launch_and_empty_scope_does_not_widen() {
    let fixture = function_scope_fixture();
    set_ownership(&fixture, &["src/lib.rs#todo::Store::empty"]);
    let empty = report(run_owned(&fixture.0, "empty-symbol", "whole", &[]), 5);
    assert_eq!(empty["status"], "no_mutants");
    assert_eq!(empty["planned_mutants"], 0);
    assert_eq!(empty["baseline"], Value::Null);

    set_ownership(&fixture, &["src/lib.rs#todo::Store::renamed"]);
    let missing = run_owned(&fixture.0, "missing-symbol", "mutant", &[]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("was not found"));
    assert!(!fixture.0.temp.0.join("missing-symbol").exists());

    fs::write(
        fixture.0.repo.join("src/lib.rs"),
        "fn save() {} fn save() {}",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#save"]);
    let ambiguous = run_owned(&fixture.0, "ambiguous-symbol", "whole", &[]);
    assert_eq!(ambiguous.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("ambiguous owned Rust function"));
    assert!(!fixture.0.temp.0.join("setup/runs").exists());
}

#[test]
fn scoped_selection_refuses_different_runner_plan_even_if_baseline_failed() {
    let fixture = function_scope_fixture();
    set_ownership(&fixture, &["src/lib.rs#todo::Store::save_more"]);
    fixture.mode("wrong-plan");
    fixture.mode("fail");
    let bad = run_owned(&fixture.0, "wrong-plan", "whole", &[]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("planned a different set"));
    assert!(bad.stdout.is_empty());
}

#[test]
fn function_ownership_follows_cross_file_aliases_without_owning_a_shadowed_function() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; use self::model::{actual as helper, unrelated as shadow};\nfn entry() -> usize { let shadow = || 0; shadow() + (helper)() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "\n\npub fn actual() -> usize { 1 }\npub fn unrelated() -> usize { 2 }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let report = report(run_owned(&fixture.0, "cross-file", "whole", &[]), 0);
    assert_eq!(fixture.runs(), ["2 3"]);
    assert_eq!(report["planned_mutants"], 2);
    assert_eq!(report["findings"][0]["mutant"]["name"], "change line 2");
    assert_eq!(report["findings"][1]["mutant"]["name"], "change line 3");
}

#[test]
fn type_declarations_do_not_shadow_imports_used_as_values() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; use model::helper; use self::model as access;\nfn entry() -> bool { #[allow(non_camel_case_types, dead_code)] type helper = bool; let access = true; helper() && access::second() && access }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "\n\npub fn helper() -> bool { true }\npub fn second() -> bool { false }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let report = report(run_owned(&fixture.0, "namespace", "whole", &[]), 0);
    assert_eq!(fixture.runs(), ["2 3 4"]);
    assert_eq!(report["planned_mutants"], 3);
}

#[test]
fn qualified_ownership_can_select_a_function_inside_a_function_local_module() {
    let fixture = MutantCacheFixture::new();
    fs::write(
        fixture.0.repo.join("src/lib.rs"),
        "pub fn outer() -> bool { mod local {\npub fn helper() -> bool { true }\n} local::helper() }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#outer::local::helper"]);
    let report = report(run_owned(&fixture.0, "local-module", "whole", &[]), 0);
    assert_eq!(fixture.runs(), ["2"]);
    assert_eq!(report["planned_mutants"], 1);
}

#[test]
fn function_ownership_stops_at_ambiguous_transitive_definitions() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry() -> usize { model::shared() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "\n\npub fn shared() -> usize { 1 }\npub fn shared() -> usize { 2 }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let report = report(
        run_owned(&fixture.0, "ambiguous-dependency", "whole", &[]),
        0,
    );
    assert_eq!(fixture.runs(), ["2"]);
    assert_eq!(report["planned_mutants"], 1);
}

#[test]
fn ownership_follows_glob_reexports_in_the_value_and_type_namespaces() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "pub(crate) mod model; mod bridge { pub(crate) use crate::model as inner; } mod exported { pub use crate::bridge::inner::*; } use crate::{exported::*, model::*};\nfn entry(store: &Store) -> bool { helper() && store.read() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store;\nimpl Store {\npub fn read(&self) -> bool { true } }\npub fn helper() -> bool { true }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let check = report(run_owned(&fixture.0, "glob-reexports", "whole", &[]), 0);
    assert_eq!(fixture.runs(), ["2 3 4"]);
    assert_eq!(check["planned_mutants"], 3);
}

#[test]
fn ownership_avoids_ambiguous_globs_and_preserves_explicit_precedence() {
    for (label, uses, expected) in [
        (
            "glob-ambiguous",
            "use crate::model::*; use crate::rival::*;",
            "2",
        ),
        (
            "glob-unknown",
            "use crate::model::*; use ::std::cmp::*;",
            "2",
        ),
        (
            "glob-explicit",
            "use crate::model::helper; use ::std::cmp::*;",
            "2 3",
        ),
    ] {
        let fixture = MutantCacheFixture::new();
        let repo = &fixture.0.repo;
        fs::write(
            repo.join("src/lib.rs"),
            format!(
                "mod model; mod rival {{ pub fn helper() -> bool {{ false }} }} {uses}\nfn entry() -> bool {{ helper() }}\n"
            ),
        )
        .unwrap();
        fs::write(
            repo.join("src/model.rs"),
            "\n\npub fn helper() -> bool { true }\npub fn unused() -> bool { false }\n",
        )
        .unwrap();
        set_ownership(&fixture, &["src/lib.rs#entry"]);
        report(run_owned(&fixture.0, label, "whole", &[]), 0);
        assert_eq!(fixture.runs(), [expected], "{label}");
    }
}

#[test]
fn ownership_respects_import_visibility_after_a_glob_reexport() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/model.rs"),
        "\n\npub fn helper() -> bool { true }\npub fn unused() -> bool { false }\n",
    )
    .unwrap();
    // A private explicit import shadows a public glob re-export of the same
    // name. The other public module remains the only visible candidate.
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; mod public { pub use crate::model::helper; } mod rival { pub use crate::model::unused as helper; } mod inner { pub use crate::rival::*; use crate::model::helper; } use crate::{public::*, inner::*};\nfn entry() -> bool { helper() }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    report(run_owned(&fixture.0, "glob-visibility", "whole", &[]), 0);
    assert_eq!(fixture.runs(), ["2 3"]);
}

#[test]
fn typed_ownership_resolves_imported_nominal_receivers_and_module_type_aliases() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; use model::Store as Imported; pub type Handle<'a> = &'a Imported;\nfn entry(input: Handle<'_>) -> usize { let local: Handle<'_> = input; local.read() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store;\nimpl Store {\npub fn read(&self) -> usize { 1 }\npub fn unrelated(&self) -> usize { 2 }\n}\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let receiver_alias = report(run_owned(&fixture.0, "typed-alias", "whole", &[]), 0);
    assert_eq!(fixture.runs(), ["2 3"]);
    assert_eq!(receiver_alias["planned_mutants"], 2);

    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store; pub type Alias = Store;\nimpl Alias {\npub fn read(&self) -> usize { 1 }\npub fn unrelated(&self) -> usize { 2 }\n}\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry(input: &model::Store) -> usize { input.read() }\n",
    )
    .unwrap();
    let alias_impl = report(run_owned(&fixture.0, "typed-alias-impl", "whole", &[]), 0);
    assert_eq!(alias_impl["planned_mutants"], 2);
    assert_eq!(fixture.runs(), ["2 3", "2 3"]);
}

#[test]
fn typed_ownership_follows_explicit_fields_and_constructor_return_types() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    let model = "pub struct Store; pub struct Outer<'a> { pub field: &'a Store }\nimpl Store {\npub fn new() -> Self { Store }\npub fn read(&self) -> usize { 1 }\n}\n";
    fs::write(repo.join("src/model.rs"), model).unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry(input: &model::Outer<'_>) -> usize { input.field.read() }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let fields = report(run_owned(&fixture.0, "typed-fields", "whole", &[]), 0);
    assert_eq!(fields["planned_mutants"], 2);
    assert_eq!(fixture.runs(), ["2 4"]);

    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry() -> usize { let local = model::Store::new(); (&local).read() }\n",
    )
    .unwrap();
    let constructors = report(run_owned(&fixture.0, "typed-constructor", "whole", &[]), 0);
    assert_eq!(constructors["planned_mutants"], 3);
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; pub struct Holder<'a> { target: &'a model::Store } impl Holder<'_> {\npub fn entry(&self) -> usize { self.target.read() }\n}\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#Holder::entry"]);
    let self_field = report(run_owned(&fixture.0, "self-field", "whole", &[]), 0);
    assert_eq!(self_field["planned_mutants"], 2);
    assert_eq!(fixture.runs(), ["2 4", "2 3 4", "2 4"]);
}

#[test]
fn typed_ownership_does_not_infer_shadowed_ambiguous_or_adjusted_receivers() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store;\nimpl Store {\npub fn read(&self) -> usize { 1 }\npub fn unrelated(&self) -> usize { 2 }\n}\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; struct Remote; impl Remote { fn read(&self) -> usize { 0 } }\nfn entry(input: &model::Store, make: impl FnOnce() -> Remote) -> usize { let input = make(); input.read() }\n",
    )
    .unwrap();
    let shadowed = report(run_owned(&fixture.0, "shadowed-type", "whole", &[]), 0);
    assert_eq!(shadowed["planned_mutants"], 1);

    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry(input: model::Store) -> usize { input.read() }\n",
    )
    .unwrap();
    let adjusted = report(run_owned(&fixture.0, "adjusted-type", "whole", &[]), 0);
    assert_eq!(adjusted["planned_mutants"], 1);

    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry(input: &model::Store) -> usize { input.read() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store;\nimpl Store {\npub fn read(&self) -> usize { 1 }\npub fn read(&self) -> usize { 2 }\n}\n",
    )
    .unwrap();
    let ambiguous = report(run_owned(&fixture.0, "ambiguous-type", "whole", &[]), 0);
    assert_eq!(ambiguous["planned_mutants"], 1);
    assert_eq!(fixture.runs(), ["2", "2", "2"]);
}

#[test]
fn typed_ownership_does_not_replace_an_accessible_trait_with_a_private_inherent_method() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; trait Read { fn read(&self) -> usize; } impl Read for model::Store { fn read(&self) -> usize { 3 } }\nfn entry(input: &model::Store) -> usize { input.read() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store;\nimpl Store {\nfn read(&self) -> usize { 1 }\npub fn unrelated(&self) -> usize { 2 }\n}\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let report = report(run_owned(&fixture.0, "private-type", "whole", &[]), 0);
    assert_eq!(report["planned_mutants"], 1);
    assert_eq!(fixture.runs(), ["2"]);
}

#[test]
fn typed_ownership_does_not_treat_an_async_call_as_its_eventual_result() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model; trait Read { fn read(self) -> usize; } impl<F: std::future::Future> Read for F { fn read(self) -> usize { 9 } }\nfn entry() -> usize { make().read() }\nasync fn make() -> model::Store { model::Store }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store;\nimpl Store {\npub fn read(self) -> usize { 7 }\npub fn other(self) -> usize { 8 }\n}\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let report = report(run_owned(&fixture.0, "async-result", "whole", &[]), 0);
    assert_eq!(report["planned_mutants"], 1);
    assert_eq!(fixture.runs(), ["2"]);
}

#[test]
fn typed_ownership_does_not_follow_inaccessible_fields_before_deref() {
    let fixture = MutantCacheFixture::new();
    let repo = &fixture.0.repo;
    fs::write(
        repo.join("src/lib.rs"),
        "mod model;\nfn entry(input: &model::Outer) -> usize { input.field.read() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/model.rs"),
        "pub struct Store; pub struct Outer { field: Store, other: Other } pub struct Other { pub field: Remote } pub struct Remote;\nimpl Store {\npub fn read(&self) -> usize { 7 }\npub fn other(&self) -> usize { 8 }\n}\nimpl Remote { pub fn read(&self) -> usize { 9 } }\nimpl std::ops::Deref for Outer { type Target = Other; fn deref(&self) -> &Other { &self.other } }\n",
    )
    .unwrap();
    set_ownership(&fixture, &["src/lib.rs#entry"]);
    let report = report(run_owned(&fixture.0, "private-field", "whole", &[]), 0);
    assert_eq!(report["planned_mutants"], 1);
    assert_eq!(fixture.runs(), ["2"]);
}

fn route_witness(law: &str, route: HistoryRoute, kind: EvidenceKind) -> RoutedLawEvidence {
    RoutedLawEvidence {
        test: "save_is_visible".to_owned(),
        route,
        kind,
        witness: LawEvidence {
            checkpoint: "saved".to_owned(),
            law: law.to_owned(),
            path: "/status".to_owned(),
        },
    }
}

fn write_route(fixture: &CacheFixture, log: &str, evidence: &RoutedLawEvidence) {
    fs::write(
        fixture.temp.0.join("setup").join(log),
        format!("{evidence}\n"),
    )
    .unwrap();
}

#[test]
fn only_behavioral_witnesses_by_the_named_law_on_a_reproducible_route_count() {
    use EvidenceKind::{Behavior, ReachAgreement};
    use HistoryRoute::*;

    for (name, route, kind, law, passed) in [
        (
            "random",
            UnpinnedRandom { observed_seed: 1 },
            Behavior,
            "example.state",
            false,
        ),
        (
            "calibration",
            Calibration {
                name: "checks check".into(),
            },
            Behavior,
            "example.state",
            false,
        ),
        (
            "agreement",
            FixedSeed { seed: 42 },
            ReachAgreement,
            "example.state",
            false,
        ),
        (
            "other-law",
            FixedSeed { seed: 42 },
            Behavior,
            "example.other",
            false,
        ),
        (
            "fixed-seed",
            FixedSeed { seed: 42 },
            Behavior,
            "example.state",
            true,
        ),
        (
            "case",
            EnumeratedCase { index: 1 },
            Behavior,
            "example.state",
            true,
        ),
        (
            "history",
            FixedHistory {
                id: "history one".into(),
            },
            Behavior,
            "example.state",
            true,
        ),
        (
            "constructed",
            Constructed {
                name: "tie case".into(),
            },
            Behavior,
            "example.state",
            true,
        ),
    ] {
        let fixture = CacheFixture::new();
        let routed = route_witness(law, route, kind);
        write_route(&fixture, "routed", &routed);
        let outcome = report(
            run_owned(&fixture, name, "whole", &["--require-reproducible"]),
            if passed { 0 } else { 1 },
        );
        assert_eq!(outcome["status"], if passed { "passed" } else { "gaps" });
        assert_eq!(outcome["runner_status"], "passed");
        assert_eq!(outcome["findings"][0]["status"], "caught");
        assert_eq!(outcome["findings"][0]["routed_evidence"], json!([routed]));
    }
}

#[test]
fn whole_cache_rejudges_legacy_records_and_audits_change_of_route() {
    let fixture = CacheFixture::new();
    let legacy = report(run_owned(&fixture, "legacy", "whole", &[]), 0);
    assert_eq!(legacy["status"], "passed");
    let strict = ["--require-reproducible"];
    let hit = report(run_owned(&fixture, "strict", "whole", &strict), 1);
    assert_eq!(hit["cache"], "hit");
    assert_eq!(hit["status"], "gaps");

    write_route(
        &fixture,
        "routed",
        &route_witness(
            "example.state",
            HistoryRoute::FixedSeed { seed: 42 },
            EvidenceKind::Behavior,
        ),
    );
    let audited = report(
        run_owned(
            &fixture,
            "audit",
            "whole",
            &["--require-reproducible", "--audit-reuse"],
        ),
        2,
    );
    assert_eq!(audited["cache"], "audit_mismatch");
    assert_eq!(audited["status"], "passed");

    let fresh = report(run_owned(&fixture, "fresh", "whole", &strict), 0);
    assert_eq!(fresh["cache"], "quarantined");
    assert_eq!(fresh["status"], "passed");
}

#[test]
fn per_mutant_audit_compares_reproducible_route_and_baseline_evidence() {
    let fixture = MutantCacheFixture::new();
    let base = &fixture.0;
    let strict = ["--require-reproducible"];
    let audit = ["--require-reproducible", "--audit-reuse"];
    let fixed = route_witness(
        "example.state",
        HistoryRoute::FixedSeed { seed: 42 },
        EvidenceKind::Behavior,
    );
    write_route(base, "route-1", &fixed);
    write_route(base, "route-2", &fixed);
    assert_eq!(
        report(run_owned(base, "first", "mutant", &strict), 0)["status"],
        "passed"
    );
    assert_eq!(
        report(run_owned(base, "hit", "mutant", &strict), 0)["mutant_cache"]["reused"],
        2
    );

    let random = route_witness(
        "example.state",
        HistoryRoute::UnpinnedRandom { observed_seed: 42 },
        EvidenceKind::Behavior,
    );
    write_route(base, "route-1", &random);
    let drift = report(run_owned(base, "audit", "mutant", &audit), 2);
    assert_eq!(drift["status"], "gaps");
    assert_eq!(drift["mutant_cache"]["audits"][0]["outcome"], "mismatch");
    assert_eq!(drift["mutant_cache"]["audits"][1]["outcome"], "matched");
    let quarantined = report(run_owned(base, "quarantined", "mutant", &strict), 1);
    assert_eq!(quarantined["mutant_cache"]["quarantined"], 1);
    assert_eq!(quarantined["mutant_cache"]["reused"], 1);
    assert_eq!(quarantined["mutant_cache"]["executed"], 1);

    write_route(base, "baseline-route", &fixed);
    let drift = report(run_owned(base, "audit-baseline", "mutant", &audit), 2);
    assert_eq!(drift["status"], "baseline_failed");
    assert_eq!(drift["runner_status"], "passed");
    assert_eq!(drift["baseline_routed_evidence"], json!([fixed]));
    assert_eq!(drift["mutant_cache"]["audits"][0]["outcome"], "mismatch");
}

#[test]
fn a_successful_baseline_cannot_report_the_same_reproducible_behavioral_violation() {
    let fixture = CacheFixture::new();
    let fixed = route_witness(
        "example.state",
        HistoryRoute::FixedHistory { id: "saved".into() },
        EvidenceKind::Behavior,
    );
    write_route(&fixture, "routed", &fixed);
    write_route(&fixture, "baseline-route", &fixed);
    let outcome = report(
        run_owned(&fixture, "baseline", "whole", &["--require-reproducible"]),
        4,
    );
    assert_eq!(outcome["status"], "baseline_failed");
    assert_eq!(outcome["runner_status"], "passed");
    assert_eq!(outcome["baseline_routed_evidence"], json!([fixed]));
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn ownership_resolves_the_active_production_functions_and_module_path() {
    let fixture = TestDir::new();
    let root = &fixture.0;
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"ownership-fixture\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[features]\nalternate = []\n[profile.test]\ndebug-assertions = false\n",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        r#"#[cfg_attr(feature = "alternate", path = "alternate.rs")]
#[cfg_attr(not(feature = "alternate"), path = "standard.rs")]
mod implementation;

// Literal module paths also make these files discoverable by cargo-mutants.
#[path = "alternate.rs"]
mod alternate_catalog;
#[path = "standard.rs"]
mod standard_catalog;

#[cfg(feature = "alternate")]
pub use implementation::Store;
#[cfg(not(feature = "alternate"))]
pub use standard_catalog::Store;

#[cfg(all(feature = "alternate", not(test), not(debug_assertions)))]
pub fn state() -> usize { 8 }
#[cfg(all(not(feature = "alternate"), not(test), not(debug_assertions)))]
pub fn state() -> usize { 7 }
#[cfg(test)]
pub fn state() -> usize { 99 }
#[cfg(all(debug_assertions, not(test)))]
pub fn state() -> usize { 98 }

fn ghost_statement() -> usize { 90 }
fn ghost_match() -> usize { 91 }
fn ghost_argument() -> usize { 92 }
fn passthrough(value: usize) -> usize { value }

pub struct Ghost;
impl Ghost {
    pub fn read(&self) -> usize { 93 }
}

pub fn entry(
    #[cfg(feature = "alternate")] receiver: &Store,
    #[cfg(not(feature = "alternate"))] receiver: &Store,
    #[cfg(any())] receiver: &Ghost,
) -> usize {
    #[cfg(any())]
    ghost_statement();
    match () {
        #[cfg(any())]
        () => ghost_match(),
        _ => passthrough(
            #[cfg(any())]
            ghost_argument(),
            receiver.read(),
        ),
    }
}
#[cfg(any())]
mod inactive;
"#,
    )
    .unwrap();
    for (file, value) in [("alternate.rs", 21), ("standard.rs", 20)] {
        fs::write(
            root.join("src").join(file),
            format!(
                "pub struct Store;\nimpl Store {{\n#[cfg(not(test))]\npub fn read(&self) -> usize {{ {value} }}\n#[cfg(test)]\npub fn read(&self) -> usize {{ 99 }}\n}}\n"
            ),
        )
        .unwrap();
    }
    fs::write(
        root.join("src/inactive.rs"),
        "pub fn inactive() -> usize { 1 }",
    )
    .unwrap();
    fs::write(
        root.join("tests/behavior.rs"),
        r#"#[test]
fn observes_production_behavior() {
    let (state, read) = if cfg!(feature = "alternate") { (8, 21) } else { (7, 20) };
    assert_eq!(ownership_fixture::state(), state);
    assert_eq!(ownership_fixture::entry(&ownership_fixture::Store), read);
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("laws.json"),
        json!({"laws":[{
            "id":"fixture.state",
            "statement":"State and Store follow the active production configuration.",
            "authority":"fixture",
            "limits":"sample crate",
            "owns":["src/lib.rs#state","src/lib.rs#entry"]
        }]})
        .to_string(),
    )
    .unwrap();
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

    for (output, flags, expected_file, expected_line) in [
        ("standard-gap", &[][..], "src/standard.rs", 19),
        (
            "alternate-gap",
            &["--features", "alternate"][..],
            "src/alternate.rs",
            17,
        ),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args([
                "gap",
                "--manifest",
                "laws.json",
                "--law",
                "fixture.state",
                "--output",
                output,
            ])
            .args(flags)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_PROFILE_TEST_DEBUG_ASSERTIONS")
            .env("CARGO_NET_OFFLINE", "true")
            .current_dir(root)
            .output()
            .unwrap();
        let result = report(run, 0);
        let findings = result["findings"].as_array().unwrap();
        assert!(
            findings
                .iter()
                .any(|finding| finding["mutant"]["file"] == expected_file),
            "{findings:?}"
        );
        assert!(
            findings.iter().all(|finding| {
                let file = &finding["mutant"]["file"];
                file == "src/lib.rs" || file == expected_file
            }),
            "{findings:?}"
        );
        assert!(
            findings.iter().all(|finding| {
                let name = finding["mutant"]["name"].as_str().unwrap();
                !name.contains("ghost_") && !name.contains("Ghost::read")
            }),
            "{findings:?}"
        );
        let state: Vec<_> = findings
            .iter()
            .filter(|finding| {
                finding["mutant"]["name"]
                    .as_str()
                    .unwrap()
                    .contains("replace state")
            })
            .collect();
        assert!(!state.is_empty(), "{findings:?}");
        assert!(
            state
                .iter()
                .all(|finding| { finding["mutant"]["span"]["start"]["line"] == expected_line }),
            "{state:?}"
        );
    }
    let manifest = root.join("laws.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    registry["laws"][0]["owns"] = json!(["src/inactive.rs#inactive"]);
    fs::write(manifest, registry.to_string()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--manifest",
            "laws.json",
            "--law",
            "fixture.state",
            "--output",
            "inactive-gap",
        ])
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_NET_OFFLINE", "true")
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&run.stderr)
            .contains("owned Rust function src/inactive.rs#inactive was not found")
    );
    assert!(!root.join("inactive-gap").exists());
}
