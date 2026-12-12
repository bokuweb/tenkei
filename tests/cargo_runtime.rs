use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::{Value, json};

fn successful(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} returned {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

fn write(root: &Path, path: &str, source: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
}

#[test]
fn builds_and_mutates_the_selected_cargo_workspace_target_in_an_isolated_checkout() {
    let fixture = tempfile::tempdir().unwrap();
    let checkout = fixture.path().join("workspace with spaces");
    fs::create_dir(&checkout).unwrap();
    write(
        &checkout,
        "Cargo.toml",
        "[workspace]\nmembers = [\"app\", \"other\"]\nresolver = \"3\"\n",
    );
    let tenkei = json!(env!("CARGO_MANIFEST_DIR"));
    write(
        &checkout,
        "app/Cargo.toml",
        &format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
            [features]\nselected = []\n[dependencies]\ntenkei = {{ path = {tenkei} }}\n"
        ),
    );
    write(
        &checkout,
        "other/Cargo.toml",
        "[package]\nname = \"other\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &checkout,
        "other/examples/runner.rs",
        "fn main() { panic!(); }\n",
    );
    write(&checkout, "app/input.txt", "7\n");
    write(
        &checkout,
        "app/selected path.rs",
        "pub fn duplicate(id: i64) -> bool {\n\
         let text = String::from(\"keep\");\n\
         if text != String::from(\"keep\") { return false; }\n\
         id == 7 && id != 0\n}\n",
    );
    write(
        &checkout,
        "app/inactive.rs",
        "pub fn duplicate(id: i64) -> bool { id == 19 }\n",
    );
    write(
        &checkout,
        "app/examples/runner.rs",
        r#"#[cfg_attr(feature = "selected", path = "../selected path.rs")]
#[cfg_attr(not(feature = "selected"), path = "../inactive.rs")]
mod todo;

use tenkei::{
    evidence::{EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence},
    mutation::{MutationSwitch, RUNTIME_VIOLATION_EXIT_CODE, with_mutation_switch},
    registry::HistoryRoute,
};

fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("--check"));
    std::fs::File::create_new("run-state").expect("each execution has a fresh checkout");
    let id = std::fs::read_to_string("input.txt").unwrap().trim().parse().unwrap();
    let switch = MutationSwitch::from_environment().unwrap();
    let (observed, switch) = with_mutation_switch(switch, || todo::duplicate(id));
    let law = "todo.unique_ids".to_owned();
    let test = "runtime-cargo".to_owned();
    let route = HistoryRoute::FixedHistory { id: "todo-duplicate".into() };
    let key = ObservationRoute { law: law.clone(), test: test.clone(), route: route.clone() };
    switch.evidence(ObservationEvidence::new(key, &[observed.into()]).unwrap())
        .append_to_capture().unwrap();
    if !observed {
        eprintln!("{}", RoutedLawEvidence {
            test, route, kind: EvidenceKind::Behavior,
            witness: LawEvidence { law, checkpoint: "duplicate".into(), path: "/status".into() },
        });
        std::process::exit(i32::from(RUNTIME_VIOLATION_EXIT_CODE));
    }
}

"#,
    );
    successful(
        Command::new("cargo")
            .current_dir(&checkout)
            .args(["generate-lockfile", "--offline"]),
    );
    successful(
        Command::new("git")
            .current_dir(&checkout)
            .args(["init", "--quiet"]),
    );
    successful(
        Command::new("git")
            .current_dir(&checkout)
            .args(["add", "."]),
    );
    successful(
        Command::new("git")
            .current_dir(&checkout)
            .args([
                "-c",
                "user.name=Tenkei",
                "-c",
                "user.email=tenkei@example.test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(["commit", "--quiet", "-m", "fixture"]),
    );
    let dirty_source = "this worktree edit must never be compiled or overwritten\n";
    write(&checkout, "app/selected path.rs", dirty_source);
    let report = fixture.path().join("report");
    let execution = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .current_dir(checkout.join("app"))
        .args([
            "cargo-runtime-gap",
            "--package",
            "app",
            "--example",
            "runner",
            "--features",
            "selected",
            "--source",
            "app/selected path.rs",
            "--output",
        ])
        .arg(&report)
        .args(["--", "--check"])
        .output()
        .unwrap();
    if !execution.status.success() {
        let log =
            fs::read_to_string(report.join("instrumented-build/stdout.jsonl")).unwrap_or_default();
        let messages = log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|message| message["reason"] == "compiler-message")
            .filter_map(|message| message["message"]["rendered"].as_str().map(str::to_owned))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "cargo-runtime-gap failed ({})\n{}\n{}\n{messages}",
            execution.status,
            String::from_utf8_lossy(&execution.stdout),
            String::from_utf8_lossy(&execution.stderr),
        );
    }

    let read_json =
        |file| -> Value { serde_json::from_slice(&fs::read(report.join(file)).unwrap()).unwrap() };
    let provenance = read_json("cargo.json");
    let sources = provenance["sources"].as_array().unwrap();
    assert!(sources.contains(&json!("app/selected path.rs")));
    assert!(!sources.contains(&json!("app/inactive.rs")));
    assert!(!sources.contains(&json!("other/examples/runner.rs")));
    let sites = read_json("sites.json");
    let result = read_json("report.json");
    let rejected = read_json("rejected-sites.json");
    assert_eq!(rejected[0]["rejected"][0]["code"], "E0277");
    assert!(
        report
            .join("instrumented-rejected-1/stdout.jsonl")
            .is_file()
    );
    assert_eq!(result["original"]["status"], "passed");
    assert_eq!(result["verdict"], "passed");
    assert_eq!(result["mutants"][0]["site"], sites[0]["site"]);
    assert_eq!(result["mutants"][0]["verdict"], "caught");
    assert_eq!(result["mutants"][1]["verdict"], "caught");
    assert_eq!(
        result["mutants"][0]["evidence"][0]["witness"]["checkpoint"],
        "duplicate"
    );
    assert_eq!(
        fs::read_to_string(checkout.join("app/selected path.rs")).unwrap(),
        dirty_source,
    );
    assert!(report.join("instrumented-build/stdout.jsonl").is_file());
    let capture: Value =
        serde_json::from_slice(&fs::read(report.join("mutant-1/runtime.ndjson")).unwrap()).unwrap();
    let short_circuited = sites[1]["site"].as_str().unwrap();
    assert_eq!(capture["sites"][short_circuited]["evaluations"], 0);
}

#[test]
fn discovers_laws_and_runs_only_their_owned_comparisons_and_exact_named_tests() {
    let fixture = tempfile::tempdir().unwrap();
    let checkout = fixture.path().join("law workspace");
    fs::create_dir(&checkout).unwrap();
    let tenkei = json!(env!("CARGO_MANIFEST_DIR"));
    write(
        &checkout,
        "Cargo.toml",
        &format!(
            "[package]\nname = \"law-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             [dependencies]\ntenkei = {{ path = {tenkei} }}\n"
        ),
    );
    write(
        &checkout,
        "src/lib.rs",
        r#"pub fn duplicate(value: i64) -> bool { let café = value; café == 7 }
pub fn toggle(value: i64) -> bool { value != 0 }
pub fn unchanged() -> bool { true }
pub fn finishes(first: i64, last: i64) -> bool {
    loop {
        if first != last { std::hint::spin_loop(); continue; }
        return true;
    }
}
"#,
    );
    write(
        &checkout,
        "tests/registered.rs",
        r#"
mod routes {
    use tenkei::{
        evidence::{EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence},
        mutation::{MutationSwitch, with_bounded_mutation_switch, with_mutation_switch},
        registry::HistoryRoute,
    };

    fn check(law: &str, test: &str, expected: bool, bounded: bool, observe: impl FnOnce() -> bool) {
        let switch = MutationSwitch::from_environment().unwrap();
        let route = HistoryRoute::FixedHistory { id: "todo".into() };
        let key = ObservationRoute { law: law.into(), test: test.into(), route: route.clone() };
        let (observed, switch) = if bounded {
            with_bounded_mutation_switch(switch, &key, observe).unwrap()
        } else {
            with_mutation_switch(switch, observe)
        };
        switch.evidence(ObservationEvidence::new(key, &[observed.into()]).unwrap())
            .append_to_capture().unwrap();
        if observed != expected {
            eprintln!("{}", RoutedLawEvidence {
                test: test.into(), route, kind: EvidenceKind::Behavior,
                witness: LawEvidence { law: law.into(), checkpoint: "command".into(), path: "/status".into() },
            });
            assert_eq!(observed, expected);
        }
    }

    tenkei::oracle_test! {
        id: "todo.duplicate",
        statement: "Repeated IDs are recognized",
        authority: "Todo ITF",
        limits: "Fixed history",
        owns: ["src/lib.rs#duplicate"],
        fn checks_duplicate() {
            check("todo.duplicate", "routes::checks_duplicate", true, false, || law_fixture::duplicate(7));
        }
    }
    tenkei::oracle_test! {
        id: "todo.toggle",
        statement: "An existing ID can toggle",
        authority: "Todo ITF",
        limits: "Fixed history",
        owns: ["src/lib.rs#toggle"],
        fn checks_toggle() {
            check("todo.toggle", "routes::checks_toggle", true, false, || law_fixture::toggle(2));
        }
    }
    tenkei::oracle_test! {
        id: "todo.failed_baseline",
        statement: "This fixture deliberately has a failing original",
        authority: "Todo ITF",
        limits: "Fixed history",
        owns: ["src/lib.rs#toggle"],
        fn checks_failed_baseline() {
            check("todo.failed_baseline", "routes::checks_failed_baseline", false, false, || law_fixture::toggle(2));
        }
    }
    tenkei::oracle_test! {
        id: "todo.unchanged",
        statement: "No comparison sites are available",
        authority: "Todo ITF",
        limits: "Fixed history",
        owns: ["src/lib.rs#unchanged"],
        fn checks_unchanged() {
            check("todo.unchanged", "routes::checks_unchanged", true, false, law_fixture::unchanged);
        }
    }
    tenkei::oracle_test! {
        id: "todo.progress",
        statement: "The comparison loop finishes",
        authority: "Bounded work on a fixed input",
        limits: "Synchronous and clock-independent",
        owns: ["src/lib.rs#finishes"],
        fn checks_progress() {
            check("todo.progress", "routes::checks_progress", true, true, || law_fixture::finishes(7, 7));
        }
    }
}
"#,
    );
    successful(
        Command::new("cargo")
            .current_dir(&checkout)
            .args(["generate-lockfile", "--offline"]),
    );
    successful(
        Command::new("git")
            .current_dir(&checkout)
            .args(["init", "--quiet"]),
    );
    successful(
        Command::new("git")
            .current_dir(&checkout)
            .args(["add", "."]),
    );
    successful(
        Command::new("git")
            .current_dir(&checkout)
            .args([
                "-c",
                "user.name=Tenkei",
                "-c",
                "user.email=tenkei@example.test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(["commit", "--quiet", "-m", "registered laws"]),
    );
    let output_dir = fixture.path().join("laws");
    let result = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .current_dir(&checkout)
        .args([
            "cargo-runtime-gap",
            "--package",
            "law-fixture",
            "--discover-laws",
            "--timeout-ms",
            "3000",
            "--output",
        ])
        .arg(&output_dir)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(4),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report,
        serde_json::from_slice::<Value>(&fs::read(output_dir.join("laws.json")).unwrap()).unwrap(),
    );
    let laws = report["laws"].as_array().unwrap();
    assert_eq!(laws.len(), 5);
    let law = |id: &str| laws.iter().find(|law| law["law"] == id).unwrap();
    let reports = |law: &Value| {
        let directory = output_dir.join(law["directory"].as_str().unwrap());
        serde_json::from_slice::<Value>(&fs::read(directory.join("report.json")).unwrap()).unwrap()
    };
    for id in ["todo.duplicate", "todo.toggle"] {
        let law = law(id);
        let report = reports(law);
        assert_eq!(law["sites"].as_array().unwrap().len(), 1);
        assert_eq!(report["mutants"][0]["site"], law["sites"][0]);
        assert_eq!(report["mutants"][0]["verdict"], "caught");
        assert_eq!(report["mutants"][0]["evidence"][0]["witness"]["law"], id);
        assert_eq!(report["original"]["test_completion"], "passed");
    }
    assert_ne!(law("todo.duplicate")["sites"], law("todo.toggle")["sites"]);
    let failed = reports(law("todo.failed_baseline"));
    assert_eq!(failed["verdict"], "baseline_failed");
    assert!(failed["mutants"].as_array().unwrap().is_empty());
    assert_eq!(law("todo.unchanged")["status"], "no_candidates");
    let progress = reports(law("todo.progress"));
    let mutant = &progress["mutants"][0];
    assert_eq!(progress["verdict"], "passed");
    assert_eq!(mutant["verdict"], "caught");
    assert_eq!(mutant["run"]["exit_code"], 87);
    assert_eq!(mutant["call_cut"]["limit"], 100000);
    assert_eq!(mutant["call_cut"]["evaluations"], 100001);
    assert_eq!(mutant["call_cut"]["selected_infections"], 100000);
    assert!(
        output_dir
            .join("target-1/instrumented-build/stdout.jsonl")
            .is_file()
    );
    assert!(!output_dir.join("target-2").exists());
}

#[test]
fn accounts_for_shared_mutant_work_in_owner_order_before_accepting_ordinary_verdicts() {
    let fixture = tempfile::tempdir().unwrap();
    let checkout = fixture.path();
    let tenkei = json!(env!("CARGO_MANIFEST_DIR"));
    write(
        checkout,
        "Cargo.toml",
        &format!(
            "[package]\nname = \"aggregate-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             [dependencies]\ntenkei = {{ path = {tenkei} }}\n"
        ),
    );
    write(
        checkout,
        "src/lib.rs",
        r#"pub fn above(value: u64, driver: impl FnOnce() -> bool) -> bool {
    if value != 0 { driver() } else { true }
}
pub fn equal(value: u64, driver: impl FnOnce() -> bool) -> bool {
    if value != 0 { driver() } else { true }
}
pub fn early(value: u64, driver: impl FnOnce() -> bool) -> bool {
    if value != 0 { driver() } else { true }
}
pub fn guarded(value: u64, driver: impl FnOnce() -> bool) -> bool {
    if value != 0 { driver() } else { true }
}
pub fn spin(value: u64, driver: impl FnOnce() -> bool) -> bool {
    if value != 0 { driver() } else { true }
}
pub fn meter(value: u64, driver: impl FnOnce() -> bool) -> bool {
    if value != 0 { driver() } else { true }
}
"#,
    );
    write(
        checkout,
        "tests/common/mod.rs",
        r#"use tenkei::{
    evidence::{EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence},
    mutation::{Comparison, MutationSwitch, compare_scoped, with_bounded_mutation_switch},
    registry::HistoryRoute,
};

pub fn driver(ticks: u64, result: bool) -> bool {
    for tick in 0..ticks {
        std::hint::black_box(compare_scoped("fixture.tick", Comparison::Equal, tick, tick));
    }
    result
}

pub fn check(law: &str, test: &str, clocked: bool, run: impl FnOnce() -> bool) {
    check_route(law, test, "aggregate", clocked, run);
}

pub fn check_route(law: &str, test: &str, history: &str, clocked: bool, run: impl FnOnce() -> bool) {
    let mut switch = MutationSwitch::from_environment().unwrap();
    switch.declare("fixture.tick");
    let route = HistoryRoute::FixedHistory { id: history.into() };
    let key = ObservationRoute { law: law.into(), test: test.into(), route: route.clone() };
    let (observed, switch) = with_bounded_mutation_switch(switch, &key, run).unwrap();
    let mut evidence = switch.evidence(ObservationEvidence::new(key, &[observed.into()]).unwrap());
    evidence.clocked = clocked;
    evidence.append_to_capture().unwrap();
    if !observed {
        eprintln!("{}", RoutedLawEvidence {
            test: test.into(), route, kind: EvidenceKind::Behavior,
            witness: LawEvidence { law: law.into(), checkpoint: "decision".into(), path: "/status".into() },
        });
        assert!(observed);
    }
}
"#,
    );
    for (owner, cases) in [
        (
            "a",
            [
                ("above", 49_999, true),
                ("equal", 49_999, true),
                ("early", 1, false),
                ("guarded", 50_000, true),
            ],
        ),
        (
            "b",
            [
                ("above", 50_000, false),
                ("equal", 49_999, false),
                ("early", 1, false),
                ("guarded", 50_000, true),
            ],
        ),
    ] {
        let mut source = String::from("mod common;\n");
        for (gate, ticks, result) in cases {
            use std::fmt::Write;
            writeln!(
                &mut source,
                r#"tenkei::oracle_test! {{
    id: "aggregate.{owner}.{gate}",
    statement: "A shared mutant obeys its owners' work bound",
    authority: "The unmutated gate",
    limits: "A fixed synchronous history",
    owns: ["src/lib.rs#{gate}"],
    fn checks_{gate}() {{
        common::check("aggregate.{owner}.{gate}", "checks_{gate}", false, || {{
            aggregate_fixture::{gate}(0, || common::driver({ticks}, {result}))
        }});
    }}
}}"#,
            )
            .unwrap();
        }
        if owner == "a" {
            source.push_str(
                r#"tenkei::oracle_test! {
    id: "aggregate.a.spin_calibration",
    statement: "A clocked sibling contributes to the file's cutoff",
    authority: "The unmutated gate",
    limits: "A fixed synchronous history",
    owns: ["src/lib.rs#spin"],
    fn spin_calibration() {
        common::check_route("aggregate.a.spin_calibration", "spin_calibration", "clocked", true, || {
            common::driver(1199, true)
        });
        common::check_route("aggregate.a.spin_calibration", "spin_calibration", "local", false, || {
            common::driver(2, true)
        });
    }
}
tenkei::oracle_test! {
    id: "aggregate.a.test_meter",
    statement: "One test's route transitions share its comparison budget",
    authority: "The unmutated gate",
    limits: "Two fixed histories",
    owns: ["src/lib.rs#meter"],
    fn checks_test_meter() {
        let mut entered = false;
        common::check_route("aggregate.a.test_meter", "checks_test_meter", "first", false, || {
            aggregate_fixture::meter(0, || {
                entered = true;
                common::driver(60_000, true)
            })
        });
        common::check_route("aggregate.a.test_meter", "checks_test_meter", "tail", false, || {
            common::driver(if entered { 60_100 } else { 1 }, true)
        });
    }
}
tenkei::oracle_test! {
    id: "aggregate.a.later",
    statement: "A later case in the same owner can also exercise the gate",
    authority: "The unmutated gate",
    limits: "A fixed synchronous history",
    owns: ["src/lib.rs#early"],
    fn checks_later() {
        common::check("aggregate.a.later", "checks_later", false, || {
            aggregate_fixture::early(0, || common::driver(1, false))
        });
    }
}
"#,
            );
        }
        let cases: &[(&str, bool, &str)] = if owner == "a" {
            &[
                ("spin_first", false, "common::driver(30, true)"),
                ("spin_stalls", true, "loop { common::driver(1, true); }"),
                ("spin_unreached", false, "false"),
            ]
        } else {
            &[("spin_followup", false, "false")]
        };
        for &(test, clocked, body) in cases {
            use std::fmt::Write;
            writeln!(
                &mut source,
                r#"tenkei::oracle_test! {{
    id: "aggregate.{owner}.{test}",
    statement: "The spin gate returns on its fixed history",
    authority: "The unmutated gate",
    limits: "A fixed synchronous history",
    owns: ["src/lib.rs#spin"],
    fn {test}() {{
        common::check("aggregate.{owner}.{test}", "{test}", {clocked}, || {{
            aggregate_fixture::spin(0, || {body})
        }});
    }}
}}"#,
            )
            .unwrap();
        }
        write(checkout, &format!("tests/owner_{owner}.rs"), &source);
    }
    write(
        checkout,
        "tests/owner_c.rs",
        r#"mod common;
tenkei::oracle_test! {
    id: "aggregate.c.failing",
    statement: "The original fails after making known calls",
    authority: "The unmutated gate",
    limits: "A fixed synchronous history",
    owns: ["src/lib.rs#guarded"],
    fn checks_failing() {
        common::check("aggregate.c.failing", "checks_failing", false, || {
            let _ = common::driver(15_000, true);
            let _ = aggregate_fixture::guarded(0, || true);
            false
        });
    }
}
"#,
    );
    successful(
        Command::new("cargo")
            .current_dir(checkout)
            .args(["generate-lockfile", "--offline"]),
    );
    successful(
        Command::new("git")
            .current_dir(checkout)
            .args(["init", "--quiet"]),
    );
    successful(Command::new("git").current_dir(checkout).args(["add", "."]));
    successful(
        Command::new("git")
            .current_dir(checkout)
            .args([
                "-c",
                "user.name=Tenkei",
                "-c",
                "user.email=tenkei@example.test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(["commit", "--quiet", "-m", "aggregate work fixture"]),
    );
    let output_dir = checkout.join("output");
    let result = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .current_dir(checkout)
        .args([
            "cargo-runtime-gap",
            "--package",
            "aggregate-fixture",
            "--discover-laws",
            "--timeout-ms",
            "5000",
            "--output",
        ])
        .arg(&output_dir)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(4),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let laws = report["laws"].as_array().unwrap();
    let law = |id: &str| laws.iter().find(|law| law["law"] == id).unwrap();
    let report_of = |id: &str| {
        let directory = law(id)["directory"].as_str().unwrap();
        let bytes = fs::read(output_dir.join(directory).join("report.json")).unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let mutants = report["mutations"].as_array().unwrap();
    let mutation_of = |id: &str| {
        let site = &law(id)["sites"][0];
        mutants
            .iter()
            .find(|mutation| &mutation["site"] == site)
            .unwrap()
    };

    let above = mutation_of("aggregate.b.above");
    assert_eq!(above["exit_code"], 0);
    assert_eq!(above["work"]["limit"], 100_000);
    assert_eq!(above["work"]["observed"], 100_001);
    assert_eq!(above["work"]["cut_at"], "tests/owner_b.rs");
    let above_report = report_of("aggregate.b.above");
    let above_run = &above_report["mutants"][0];
    assert_eq!(above_run["run"]["test_completion"], "failed");
    assert_eq!(above_run["verdict"], "caught");
    assert_eq!(
        above_run["aggregate_cut"],
        json!({
            "limit": 100_000,
            "reached": 100_001,
            "routes": [{
                "key": {
                    "law": "aggregate.b.above",
                    "test": "checks_above",
                    "route": {"kind": "fixed_history", "id": "aggregate"},
                },
                "calls": 50_001,
            }],
        })
    );
    assert!(above_run.get("evidence").is_none());

    let equal = mutation_of("aggregate.b.equal");
    assert_eq!(equal["exit_code"], 0);
    assert_eq!(equal["work"]["observed"], 100_000);
    assert!(equal["work"].get("cut_at").is_none());
    let equal_report = report_of("aggregate.b.equal");
    let equal_run = &equal_report["mutants"][0];
    assert!(equal_run.get("aggregate_cut").is_none());
    assert_eq!(
        equal_run["evidence"][0]["witness"]["checkpoint"],
        "decision"
    );

    let early = mutation_of("aggregate.a.early");
    assert_eq!(early["exit_code"], 0);
    assert_eq!(early["work"]["observed"], 2);
    let early_report = report_of("aggregate.b.early");
    assert!(early_report["mutants"].as_array().unwrap().is_empty());
    assert_eq!(
        early_report["skipped_sites"],
        law("aggregate.b.early")["sites"]
    );
    assert_eq!(
        report_of("aggregate.a.later")["skipped_sites"],
        law("aggregate.a.later")["sites"]
    );

    let guarded = mutation_of("aggregate.b.guarded");
    assert_eq!(guarded["work"]["limit"], 162_030);
    assert_eq!(guarded["work"]["observed"], 100_002);
    assert!(guarded["work"].get("cut_at").is_none());
    assert_eq!(guarded["exit_code"], 1);
    let spin = mutation_of("aggregate.a.spin_stalls");
    assert_eq!(spin["exit_code"], 0);
    assert!(spin["work"].get("cut_at").is_none());
    assert_eq!(spin["work"]["observed"], 32);
    let spin_report = report_of("aggregate.a.spin_stalls");
    let spin_cut = &spin_report["mutants"][0];
    assert_eq!(spin_cut["verdict"], "survived");
    assert_eq!(spin_cut["run"]["exit_code"], 87);
    assert_eq!(spin_cut["unjudged_call_cut"]["reason"], "clocked_baseline");
    let receipt = &spin_cut["unjudged_call_cut"]["cut"];
    assert_eq!(receipt["limit"], 120_100);
    assert_eq!(receipt["evaluations"], 120_101);
    assert_eq!(receipt["selected_infections"], 1);
    assert!(spin_cut.get("call_cut").is_none());
    let unreached = report_of("aggregate.a.spin_unreached");
    assert!(unreached["mutants"].as_array().unwrap().is_empty());
    assert_eq!(
        unreached["skipped_sites"],
        law("aggregate.a.spin_unreached")["sites"]
    );
    let followup = report_of("aggregate.b.spin_followup");
    assert_eq!(followup["mutants"][0]["verdict"], "caught");
    assert_eq!(
        followup["mutants"][0]["evidence"][0]["witness"]["checkpoint"],
        "decision"
    );
    let test_meter = mutation_of("aggregate.a.test_meter");
    assert_eq!(test_meter["exit_code"], 0);
    assert_eq!(test_meter["work"]["observed"], 60_001);
    let test_meter_report = report_of("aggregate.a.test_meter");
    let test_cut = &test_meter_report["mutants"][0];
    assert_eq!(test_cut["verdict"], "caught");
    assert_eq!(test_cut["run"]["exit_code"], 87);
    assert_eq!(test_cut["call_cut"]["key"]["route"]["id"], "tail");
    assert_eq!(test_cut["call_cut"]["limit"], 120_100);
    assert_eq!(test_cut["call_cut"]["evaluations"], 120_101);
    assert_eq!(test_cut["call_cut"]["selected_infections"], 1);
    let failing = report_of("aggregate.c.failing");
    assert_eq!(failing["verdict"], "baseline_failed");
    assert!(failing["mutants"].as_array().unwrap().is_empty());
}
