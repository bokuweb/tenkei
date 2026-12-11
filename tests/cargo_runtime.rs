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
