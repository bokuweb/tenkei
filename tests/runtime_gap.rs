use std::{
    env, fs,
    path::Path,
    process::{Command, Output},
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use tenkei::{
    evidence::{
        EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence,
    },
    mutation::{
        ACTIVE_MUTATION_ENV, MutationSwitch, RUNTIME_CAPTURE_ENV, RUNTIME_VIOLATION_EXIT_CODE,
        RuntimeWorkPolicy,
    },
    registry::HistoryRoute,
};

const FIXTURE: &str = "TENKEI_RUNTIME_GAP_FIXTURE";
const TEST: &str = "instrumented_executable";
const LAW: &str = "todo.unique_ids";

fn route(name: &str) -> HistoryRoute {
    HistoryRoute::Constructed { name: name.into() }
}

#[test]
fn instrumented_executable() {
    let Ok(mode) = env::var(FIXTURE) else {
        return;
    };
    let capture = env::var_os(RUNTIME_CAPTURE_ENV).expect("assigned capture path");
    let active = env::var(ACTIVE_MUTATION_ENV).ok();
    let mut switch = MutationSwitch::from_environment().unwrap();
    let changed = switch.choose("changed", false, true);
    let ignored = switch.choose("ignored", false, true);
    assert!(switch.choose("equivalent", true, true));
    switch.declare("unreached");
    if mode.starts_with("work_") {
        let extra = match (ignored, mode.as_str()) {
            (false, _) => 0,
            (true, "work_at_bound") => 4,
            (true, _) => 5,
        };
        for _ in 0..22 + extra {
            switch.choose("downstream", false, false);
        }
    }

    if active.as_deref() == Some("missing") {
        return;
    }
    let key = ObservationRoute {
        law: LAW.into(),
        test: TEST.into(),
        route: route("deterministic"),
    };
    let observation = ObservationEvidence::new(key, &[json!(changed)]).unwrap();
    let mut evidence = switch.evidence(observation);
    if mode.starts_with("work_") {
        evidence.work = Some(RuntimeWorkPolicy {
            ratio_hundredths: (mode != "work_unbounded").then_some(116),
        });
    }
    evidence.append_to_capture().unwrap();

    if active.is_none() {
        assert_ne!(mode, "failed_clean", "clean command failed");
        return;
    }
    assert!(Path::new(&capture).is_absolute());
    match mode.as_str() {
        "malformed" => fs::write(capture, b"invalid JSON\n").unwrap(),
        "partial" => fs::write(capture, serde_json::to_vec(&evidence).unwrap()).unwrap(),
        "duplicate" => evidence.append_to_capture().unwrap(),
        "wrong_active" => {
            let mut evidence = evidence;
            evidence.active = None;
            let mut row = serde_json::to_vec(&evidence).unwrap();
            row.push(b'\n');
            fs::write(capture, row).unwrap();
        }
        "caught"
        | "wrong_test"
        | "wrong_route"
        | "wrong_law"
        | "reach_only"
        | "unrelated_after_witness"
        | "multiple_witnesses"
        | "passed_with_witness"
        | "timeout" => {
            let witness = RoutedLawEvidence {
                test: if mode == "wrong_test" {
                    "other_test"
                } else {
                    TEST
                }
                .into(),
                route: route(if mode == "wrong_route" {
                    "other_route"
                } else {
                    "deterministic"
                }),
                kind: if mode == "reach_only" {
                    EvidenceKind::ReachAgreement
                } else {
                    EvidenceKind::Behavior
                },
                witness: LawEvidence {
                    law: if mode == "wrong_law" {
                        "other_law"
                    } else {
                        LAW
                    }
                    .into(),
                    checkpoint: "ids".into(),
                    path: "$.ids".into(),
                },
            };
            eprintln!("{witness}");
            match mode.as_str() {
                "passed_with_witness" => {}
                "timeout" => thread::sleep(Duration::from_secs(5)),
                "unrelated_after_witness" => panic!("unrelated failure after logging"),
                "multiple_witnesses" => {
                    let mut second = witness;
                    second.route = route("other_route");
                    eprintln!("{second}");
                    std::process::exit(i32::from(RUNTIME_VIOLATION_EXIT_CODE));
                }
                _ => std::process::exit(i32::from(RUNTIME_VIOLATION_EXIT_CODE)),
            }
        }
        "unrelated" | "work_failure" => panic!("unrelated failure"),
        _ => {}
    }
}

fn run(mode: &str, sites: &[&str], timeout_ms: &str, output: &Path) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
    command.arg("runtime-gap");
    for site in sites {
        command.args(["--site", site]);
    }
    command
        .arg("--output")
        .arg(output)
        .args(["--timeout-ms", timeout_ms, "--"])
        .arg(env::current_exe().unwrap())
        .args(["--exact", TEST])
        .env(FIXTURE, mode)
        .env(ACTIVE_MUTATION_ENV, "ambient")
        .env(RUNTIME_CAPTURE_ENV, output.join("wrong-capture"));
    command.output().unwrap()
}

fn report(code: i32, output: &Output, path: &Path) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let saved: Value =
        serde_json::from_slice(&fs::read(path.join("report.json")).unwrap()).unwrap();
    assert_eq!(report, saved);
    report
}

#[test]
fn runner_preserves_two_clean_captures_and_classifies_each_selected_site() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("report");
    let sites = ["changed", "ignored", "equivalent", "unreached", "missing"];
    let result = run("none", &sites, "2000", &output);
    let report = report(1, &result, &output);
    assert_eq!(report["verdict"], "survived");
    let mut clean = Vec::new();
    for (index, directory) in ["clean", "clean-repeat"].into_iter().enumerate() {
        assert_eq!(report["baseline"][index]["directory"], directory);
        assert_eq!(report["baseline"][index]["status"], "passed");
        let row: Value = serde_json::from_slice(
            &fs::read(output.join(directory).join("runtime.ndjson")).unwrap(),
        )
        .unwrap();
        assert_eq!(row["active"], Value::Null);
        assert_eq!(row["sites"]["unreached"]["evaluations"], 0);
        assert_eq!(row["observation"]["digest"].as_str().unwrap().len(), 64);
        assert!(row["observation"].get("values").is_none());
        clean.push(row);
    }
    assert_eq!(clean[0], clean[1]);
    assert!(!output.join("wrong-capture").exists());
    let classifications = [
        "not_judged",
        "not_observed",
        "not_infected",
        "unreached",
        "indeterminate",
    ];
    let mutants = report["mutants"].as_array().unwrap();
    assert_eq!(mutants.len(), sites.len());
    for (index, (site, classification)) in sites.into_iter().zip(classifications).enumerate() {
        let mutant = &mutants[index];
        let directory = format!("mutant-{}", index + 1);
        assert_eq!(mutant["site"], site);
        assert_eq!(mutant["run"]["directory"], directory);
        assert_eq!(mutant["run"]["status"], "passed");
        assert_eq!(mutant["diagnostic"]["classification"], classification);
        let run = output.join(directory);
        assert!(run.join("stdout.log").is_file());
        assert!(run.join("stderr.log").is_file());
        if site != "missing" {
            let row: Value =
                serde_json::from_slice(&fs::read(run.join("runtime.ndjson")).unwrap()).unwrap();
            assert_eq!(row["active"], site);
        }
    }
}

#[test]
fn caught_requires_a_failed_matching_behavioral_witness_with_observed_change() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("caught");
    let result = run("caught", &["changed"], "2000", &output);
    let caught = report(0, &result, &output);
    assert_eq!(caught["verdict"], "passed");
    assert_eq!(caught["mutants"][0]["verdict"], "caught");
    assert_eq!(caught["mutants"][0]["run"]["status"], "failed");
    assert_eq!(caught["mutants"][0]["evidence"][0]["witness"]["law"], LAW);
    assert!(caught["mutants"][0].get("diagnostic").is_none());

    for mode in [
        "wrong_test",
        "wrong_route",
        "wrong_law",
        "reach_only",
        "unrelated",
        "unrelated_after_witness",
        "multiple_witnesses",
    ] {
        let output = temp.path().join(mode);
        let result = run(mode, &["changed"], "2000", &output);
        let record = report(2, &result, &output);
        assert_eq!(record["mutants"][0]["verdict"], "unattributed_failure");
        assert!(record["mutants"][0].get("evidence").is_none());
    }
    let output = temp.path().join("unchanged_trace");
    let result = run("caught", &["ignored"], "2000", &output);
    let record = report(2, &result, &output);
    assert_eq!(record["mutants"][0]["verdict"], "unattributed_failure");
    assert_eq!(
        record["mutants"][0]["diagnostic"]["classification"],
        "not_observed"
    );

    let output = temp.path().join("passed_with_witness");
    let result = run("passed_with_witness", &["changed"], "2000", &output);
    assert_eq!(
        report(1, &result, &output)["mutants"][0]["verdict"],
        "survived"
    );
}

#[test]
fn exact_work_bound_can_catch_an_otherwise_passing_mutation() {
    let temp = tempfile::tempdir().unwrap();
    for (mode, code) in [
        ("work_at_bound", 1),
        ("work_over_bound", 0),
        ("work_unbounded", 1),
        ("work_failure", 2),
    ] {
        let output = temp.path().join(mode);
        let result = run(mode, &["ignored"], "2000", &output);
        let record = report(code, &result, &output);
        let mutant = &record["mutants"][0];
        let route = if code == 0 {
            assert_eq!(mutant["verdict"], "caught");
            assert_eq!(mutant["run"]["status"], "passed");
            assert!(mutant.get("evidence").is_none());
            &mutant["work_evidence"][0]
        } else {
            assert!(mutant.get("work_evidence").is_none());
            &mutant["diagnostic"]["routes"][0]
        };
        assert_eq!(route["classification"], "extra_work");
        assert_eq!(route["key"]["test"], TEST);
        assert_eq!(route["work"]["baseline"], 25);
        assert_eq!(
            route["work"]["observed"],
            if mode == "work_at_bound" { 29 } else { 30 }
        );
        assert_eq!(
            route["work"]["exceeded"],
            code == 0 || mode == "work_failure"
        );
    }
}

#[test]
fn timeout_and_failed_clean_commands_keep_distinct_outcomes() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("timeout");
    let result = run("timeout", &["changed"], "400", &output);
    let record = report(3, &result, &output);
    assert_eq!(record["mutants"][0]["run"]["status"], "timeout");
    assert!(record["mutants"][0].get("evidence").is_none());
    assert!(output.join("mutant-1/runtime.ndjson").is_file());

    let output = temp.path().join("failed_clean");
    let result = run("failed_clean", &["changed"], "2000", &output);
    let record = report(4, &result, &output);
    assert_eq!(record["verdict"], "baseline_failed");
    assert_eq!(record["baseline"][0]["status"], "failed");
    assert_eq!(record["baseline"][1]["status"], "failed");
    assert_eq!(record["mutants"], json!([]));
}

#[test]
fn malformed_duplicate_or_misattributed_capture_is_invalid() {
    let temp = tempfile::tempdir().unwrap();
    for (mode, error) in [
        ("malformed", "expected"),
        ("partial", "incomplete runtime capture record"),
        ("duplicate", "duplicate runtime capture route"),
        ("wrong_active", "does not match the requested active site"),
    ] {
        let output = temp.path().join(mode);
        let result = run(mode, &["changed"], "2000", &output);
        let record = report(2, &result, &output);
        assert_eq!(record["mutants"][0]["run"]["status"], "passed");
        assert_eq!(record["mutants"][0]["verdict"], "invalid_capture");
        assert!(
            record["mutants"][0]["run"]["capture_error"]
                .as_str()
                .unwrap()
                .contains(error)
        );
    }
}

#[test]
fn rejects_duplicate_sites_and_existing_output_without_overwriting() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("duplicate");
    let result = run("none", &["changed", "changed"], "2000", &output);
    assert_eq!(result.status.code(), Some(2));
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains("duplicate runtime-gap site")
    );
    assert!(!output.exists());

    let output = temp.path();
    let existing = output.join("report.json");
    fs::write(&existing, b"existing report").unwrap();
    let result = run("none", &["changed"], "2000", output);
    assert_eq!(result.status.code(), Some(2));
    assert_eq!(fs::read(existing).unwrap(), b"existing report");
}
