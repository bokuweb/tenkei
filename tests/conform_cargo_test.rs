#![cfg(unix)]

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const STOCK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/npm/template/stock.itf.json");

/// `src/main.rs` and `tests/app.rs` share the target name `app`, so Cargo reports
/// two executables called `app` when it builds the integration test.
const DRIVER: &str = r##"
fn drive(allow_oversell: bool) {
    println!("[\"noise on stdout\"]");
    assert!(std::path::Path::new("Cargo.toml").exists());
    let commands = std::fs::read_to_string(std::env::var("TENKEI_COMMANDS").unwrap()).unwrap();
    let mut remaining = 1;
    let observations: Vec<_> = commands
        .trim_matches(['[', ']'])
        .split(',')
        .map(|command| {
            let accepted = command == r#""start""# || remaining > 0 || allow_oversell;
            if command == r#""reserve""# && accepted {
                remaining -= 1;
            }
            format!(r#"{{"remaining":{remaining},"accepted":{accepted}}}"#)
        })
        .collect();
    let path = std::env::var("TENKEI_OBSERVATIONS").unwrap();
    std::fs::write(path, format!("[{}]", observations.join(","))).unwrap();
}

#[test]
#[ignore = "driven by tenkei conform"]
fn replay() {
    drive(false);
}

#[test]
#[ignore = "driven by tenkei conform"]
fn oversell() {
    drive(true);
}

#[test]
fn silent() {}

#[test]
#[ignore = "always fails"]
fn broken() {
    panic!("stock service is down");
}
"##;

fn package(root: &Path, name: &str) {
    for (file, text) in [
        (
            "Cargo.toml",
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
        ),
        (
            "Cargo.lock",
            format!("version = 4\n\n[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
        ),
        (
            "src/lib.rs",
            format!("#[cfg(test)]\nmod stock {{{DRIVER}}}\n"),
        ),
        (
            "src/main.rs",
            format!("fn main() {{}}\n#[cfg(test)]\nmod stock {{{DRIVER}}}\n"),
        ),
        ("tests/app.rs", DRIVER.into()),
    ] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn conform(dir: &Path, target: &Path, options: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["conform", "stock.no_oversell", "--trace", STOCK])
        .args(options)
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap()
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    package(dir.path(), "app");
    let target = dir.path().join("target");
    (dir, target)
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

fn rejected(output: &Output, message: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

#[test]
fn replays_through_the_test_executable_of_each_target_kind() {
    let (dir, target) = fixture();
    for options in [
        ["--test", "app", "--exact", "replay"].as_slice(),
        &["--bin", "app", "--exact", "stock::replay"],
        &["--lib", "--exact", "stock::replay"],
    ] {
        let output = conform(dir.path(), &target, options);
        assert!(output.status.success(), "{options:?}: {output:?}");
        assert_eq!(report(&output)["status"], "passed");
    }
    // Cargo runs tests from the package root, wherever it is invoked.
    let nested = conform(
        &dir.path().join("src"),
        &target,
        &["--trace", STOCK, "--test", "app", "--exact", "replay"],
    );
    assert_eq!(report(&nested)["status"], "passed");

    let oversold = conform(
        dir.path(),
        &target,
        &["--test", "app", "--exact", "oversell"],
    );
    assert_eq!(oversold.status.code(), Some(1));
    let mismatch = &report(&oversold)["divergences"][0]["mismatch"];
    assert_eq!(mismatch["step"], 2);
}

#[test]
fn rejects_tests_that_did_not_drive_the_history() {
    let (dir, target) = fixture();
    let run = |name| conform(dir.path(), &target, &["--test", "app", "--exact", name]);
    rejected(&run("repla"), "no test named \"repla\" in --test app");
    rejected(&run("silent"), "without writing TENKEI_OBSERVATIONS");
    let broken = run("broken");
    rejected(&broken, "driver failed");
    rejected(&broken, "stock service is down");
}

#[test]
fn rejects_a_selection_with_several_test_executables() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["app", "other"] {
        package(&dir.path().join(name), name);
    }
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"other\"]\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"other\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let target = dir.path().join("target");
    let options = ["--lib", "--exact", "stock::replay"];
    rejected(
        &conform(dir.path(), &target, &options),
        "expected one test executable, found 2",
    );
    let member = conform(&dir.path().join("app"), &target, &options);
    assert_eq!(report(&member)["status"], "passed");
}

#[test]
fn requires_exactly_one_driver() {
    let dir = tempfile::tempdir().unwrap();
    for options in [
        [].as_slice(),
        &["--lib"],
        &["--exact", "replay"],
        &["--lib", "--test", "app", "--exact", "replay"],
        &["--lib", "--exact", "replay", "--", "true"],
        &["--"],
    ] {
        rejected(
            &conform(dir.path(), dir.path(), options),
            "tenkei conform <law>",
        );
    }
}
