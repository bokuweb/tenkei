#![cfg(unix)]

use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

fn write_fixture(root: &Path) {
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"law-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "pub fn okay() -> bool { true }\npub fn broken() -> bool { false }\npub fn shared() -> bool { true }\npub fn unchecked() -> bool { true }\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/oracle.rs"),
        r##"mod tests {
#[test]
fn passing() {
    if !(law_fixture::okay() && law_fixture::shared()) {
        println!(
            "TENKEI_ORACLE_ROUTED_VIOLATION {}",
            r#"{"test":"tests::passing","route":{"kind":"fixed_seed","seed":1},"kind":"behavior","witness":{"law":"demo.health","checkpoint":"check", "path":""}}"#,
        );
        panic!("healthy law rejected the mutant");
    }
}
#[test]
fn failing() { assert!(law_fixture::broken()); }
}
"##,
    )
    .unwrap();
    let manifest = json!({
        "laws": [
            {"id":"demo.health","statement":"healthy", "authority":"fixture", "limits":"test",
             "owns":["src/lib.rs#okay", "src/lib.rs#shared"]},
            {"id":"demo.broken","statement":"baseline failure", "authority":"fixture", "limits":"test",
             "owns":["src/lib.rs#broken", "src/lib.rs#shared"]},
            {"id":"demo.unavailable","statement":"test unavailable", "authority":"fixture", "limits":"test",
             "owns":["src/lib.rs#unchecked"]},
        ],
    });
    let bindings = json!({
        "bindings": [
            {"law":"demo.health","package":"law-fixture","target":"oracle","test":"tests::passing"},
            {"law":"demo.broken","package":"law-fixture","target":"oracle","test":"tests::failing"},
            {"law":"demo.unavailable","package":"law-fixture","target":"oracle","test":"tests::not_registered"},
        ],
    });
    fs::write(root.join("laws.json"), manifest.to_string()).unwrap();
    fs::write(root.join("bindings.json"), bindings.to_string()).unwrap();
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn real_runner_isolates_failed_and_unselected_laws_in_the_same_libtest_target() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    write_fixture(root);
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--manifest",
            "laws.json",
            "--law-tests",
            "bindings.json",
            "--output",
            "gap",
            "--require-reproducible",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(4),
        "{}",
        String::from_utf8_lossy(&output.stderr),
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report,
        serde_json::from_slice::<Value>(&fs::read(root.join("gap/report.json")).unwrap()).unwrap()
    );
    assert_eq!(report["status"], "provisional");
    assert_eq!(report["provisional"], true);
    assert_eq!(report["require_reproducible"], true);
    let laws = report["laws"].as_array().unwrap();
    assert_eq!(laws[0]["baseline"], "failed");
    assert_eq!(laws[1]["baseline"], "passed");
    assert_eq!(laws[2]["baseline"], "test_unavailable");
    assert!(laws.iter().all(|law| law["binding"].get("file").is_none()));
    assert!(Path::new(laws[1]["baseline_log"].as_str().unwrap()).is_file());

    let findings = report["findings"].as_array().unwrap();
    let candidate = |name: &str| {
        findings
            .iter()
            .find(|finding| {
                finding["mutant"]["name"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("replace {name} ->"))
            })
            .unwrap()
    };
    assert_eq!(candidate("okay")["status"], "caught");
    assert_eq!(candidate("broken")["status"], "blocked");
    assert_eq!(candidate("shared")["status"], "caught");
    assert_eq!(
        candidate("shared")["laws"],
        json!({"demo.broken":"blocked", "demo.health":"caught"})
    );
    assert_eq!(candidate("unchecked")["status"], "blocked");
    assert!(
        findings
            .iter()
            .all(|finding| finding.get("owners").is_none())
    );
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn omitted_target_uses_the_exact_test_in_the_library_harness() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    write_fixture(root);
    fs::write(
        root.join("src/lib.rs"),
        r#"pub fn okay() -> bool { true }
pub fn shared() -> bool { true }
#[cfg(test)]
mod laws {
    #[test]
    fn selected() { assert!(super::okay() && super::shared()); }
    #[test]
    fn unrelated() { panic!("must not be run"); }
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("bindings.json"),
        json!({"bindings":[{"law":"demo.health","package":"law-fixture","test":"laws::selected"}]})
            .to_string(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--manifest",
            "laws.json",
            "--law-tests",
            "bindings.json",
            "--output",
            "gap",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "passed");
    assert_eq!(report["laws"][0]["baseline"], "passed");
    assert_eq!(report["findings"].as_array().unwrap().len(), 2);
}

#[test]
fn editing_a_whole_owned_file_for_a_later_law_discards_the_aggregate() {
    use std::{env, os::unix::fs::PermissionsExt};

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("fake")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    for name in ["first", "later"] {
        fs::write(
            root.join(format!("src/{name}.rs")),
            "fn observed() -> bool { true }",
        )
        .unwrap();
    }
    let candidates = ["first", "later"].map(|file| {
        json!({
            "file": format!("src/{file}.rs"),
            "span": {"start": {"line": 1, "column": 1}, "end": {"line": 1, "column": 2}},
            "package": "demo",
            "name": format!("change {file}"),
            "replacement": "false",
            "genre": "FnValue",
        })
    });
    for (name, candidate) in ["first", "later"].into_iter().zip(candidates) {
        fs::write(
            root.join(format!("{name}.json")),
            json!([candidate]).to_string(),
        )
        .unwrap();
        fs::write(root.join(format!("outcomes-{name}.json")), json!({
            "cargo_mutants_version":"27.1.0",
            "outcomes":[
                {"scenario":"Baseline","summary":"Success","log_path":"log/baseline"},
                {"scenario":{"Mutant":candidate},"summary":"MissedMutant","log_path":"log/mutant"},
            ],
        }).to_string()).unwrap();
    }
    fs::write(root.join("laws.json"), json!({
        "laws":[
            {"id":"demo.first","statement":"first","authority":"test","limits":"fixture","owns":["src/first.rs"]},
            {"id":"demo.later","statement":"later","authority":"test","limits":"fixture","owns":["src/later.rs"]},
        ],
    }).to_string()).unwrap();
    fs::write(
        root.join("bindings.json"),
        json!({
            "bindings":[
                {"law":"demo.first","package":"demo","test":"first"},
                {"law":"demo.later","package":"demo","test":"later"},
            ],
        })
        .to_string(),
    )
    .unwrap();
    let runner = root.join("fake/cargo");
    fs::write(&runner, r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{"workspace_root":"%s","packages":[{"name":"demo","manifest_path":"%s/Cargo.toml","targets":[]}]}' "$PWD" "$PWD"
  exit 0
fi
test "$1" = mutants
test "$2" = --no-config
if [ "$3" = --list ]; then
  file="${5#--file=src/}"
  cat "${file%.rs}.json"
  exit 0
fi
test "$3" = --cargo-arg=--target-dir=target
shift
test "$3" = --output
test "$5" = --file=src/first.rs
dir="$4/mutants.out"
mkdir -p "$dir/log"
cp first.json "$dir/mutants.json"
cp outcomes-first.json "$dir/outcomes.json"
printf '%s\n' 'running 1 test' 'test first ... ok' 'test result: ok. 1 passed; 0 failed; 0 ignored;' > "$dir/log/baseline"
cp "$dir/log/baseline" "$dir/log/mutant"
printf '%s\n' 'fn observed() -> bool { false }' > src/later.rs
exit 2
"#).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();

    let path = env::join_paths(
        std::iter::once(root.join("fake"))
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--manifest",
            "laws.json",
            "--law-tests",
            "bindings.json",
            "--output",
            "gap",
        ])
        .current_dir(root)
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("src/later.rs changed during gap selection or execution"),
        "{stderr}"
    );
    assert!(!root.join("gap/report.json").exists());
    assert!(!root.join("gap/law-2").exists());
}
