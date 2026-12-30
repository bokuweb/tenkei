#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["gap", "--file", "src/lib.rs"])
        .args(args)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("CARGO_TARGET_DIR")
        .current_dir(root)
        .output()
        .unwrap()
}

fn workspace(root: &Path, source: &str) {
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"gap-timeouts\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), source).unwrap();
    fs::write(root.join(".gitignore"), "/target/\n").unwrap();
    for (tool, args) in [
        ("git", &["init", "--quiet"][..]),
        ("cargo", &["generate-lockfile", "--offline"][..]),
    ] {
        let output = Command::new(tool)
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::create_dir(root.join("target")).unwrap();
}

fn report(output: Output, exit_code: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(exit_code),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn invalid_timeouts_fail_before_creating_the_output_directory() {
    let fixture = tempfile::tempdir().unwrap();
    for (flag, value) in [
        ("--build-timeout-ms", "0"),
        ("--test-timeout-ms", "-1"),
        ("--test-timeout-ms", "1.5"),
        ("--build-timeout-ms", "18446744073709551616"),
    ] {
        let output = run(fixture.path(), &["--output", "gap", flag, value]);
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("{flag} expects")));
        assert!(!fixture.path().join("gap").exists());
    }
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn real_runner_distinguishes_build_and_test_timeouts_from_caught_mutants() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    workspace(
        root,
        r#"
pub fn build_wait() -> bool { false }
pub fn test_wait() -> bool { false }
pub fn detected() -> bool { true }

#[cfg(test)]
#[test]
fn check() {
    if test_wait() {
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
    assert!(detected());
}
"#,
    );
    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let source = std::fs::read_to_string("src/lib.rs").unwrap();
    let body = source.split_once("fn build_wait() -> bool").unwrap().1;
    if body.split_once('}').unwrap().0.contains("true") {
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}
"#,
    )
    .unwrap();

    let result = report(
        run(
            root,
            &[
                "--output",
                "target/gap",
                "--build-timeout-ms",
                "1500",
                "--test-timeout-ms",
                "2500",
            ],
        ),
        3,
    );
    assert_eq!(result["baseline"], "passed");
    assert_eq!(result["status"], "timeout");
    let findings = result["findings"].as_array().unwrap();
    for (function, status) in [
        ("build_wait", "timeout"),
        ("test_wait", "timeout"),
        ("detected", "caught"),
    ] {
        let finding = findings
            .iter()
            .find(|finding| {
                finding["mutant"]["name"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("replace {function} ->"))
            })
            .unwrap();
        assert_eq!(finding["status"], status);
        if status == "timeout" {
            assert_eq!(finding["evidence"], serde_json::json!([]));
        }
    }

    let source = root.join("src/lib.rs");
    let baseline_stalls = fs::read_to_string(&source)
        .unwrap()
        .replace("if test_wait() {", "if !test_wait() {");
    fs::write(source, baseline_stalls).unwrap();
    let result = report(
        run(
            root,
            &["--output", "target/baseline", "--test-timeout-ms", "2500"],
        ),
        4,
    );
    assert_eq!(result["baseline"], "timeout");
    assert_eq!(result["status"], "baseline_failed");
    assert_eq!(result["findings"], serde_json::json!([]));
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn changing_either_timeout_invalidates_each_cache() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    workspace(
        root,
        "pub fn detected() -> bool { true }\n#[test]\nfn check() { assert!(detected()); }\n",
    );
    for mode in ["whole", "mutant"] {
        for (attempt, (build, test, hit)) in [
            ("10000", "10000", false),
            ("10000", "10000", true),
            ("10000", "11000", false),
            ("11000", "11000", false),
            ("11000", "11000", true),
        ]
        .into_iter()
        .enumerate()
        {
            let result = report(
                run(
                    root,
                    &[
                        "--output",
                        &format!("target/{mode}-{attempt}"),
                        "--cache",
                        "target/cache",
                        "--cache-mode",
                        mode,
                        "--build-timeout-ms",
                        build,
                        "--test-timeout-ms",
                        test,
                    ],
                ),
                0,
            );
            if mode == "whole" {
                assert_eq!(result["cache"], if hit { "hit" } else { "miss" });
            } else {
                assert_eq!(result["mutant_cache"]["hits"], usize::from(hit));
                assert_eq!(result["mutant_cache"]["misses"], usize::from(!hit));
            }
        }
    }
}

/// A build cache can replace `cargo` and give every worker one target directory.
/// A test then runs the binary of another mutant and reports a false result.
#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn workers_do_not_share_a_target_directory_set_by_a_cargo_wrapper() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("workspace");
    fs::create_dir(&root).unwrap();
    workspace(
        &root,
        r#"
pub fn detected() -> bool { true }
pub fn unchecked() -> bool { true }

#[cfg(test)]
#[test]
fn check() {
    assert!(detected());
}
"#,
    );
    let shared = fixture.path().join("shared");
    let bin = fixture.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let wrapper = bin.join("cargo");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexport CARGO_TARGET_DIR='{}'\nexec '{}' \"$@\"\n",
            shared.display(),
            env!("CARGO")
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths([bin].into_iter().chain(std::env::split_paths(&path))).unwrap();

    let result = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["gap", "--file", "src/lib.rs", "--output", "target/gap"])
            .env("PATH", path)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_MUTANTS_JOBS", "2")
            .current_dir(&root)
            .output()
            .unwrap(),
        1,
    );
    let status = |name: &str| {
        let findings = result["findings"].as_array().unwrap().iter();
        let found = findings.filter(|f| f["mutant"]["name"].as_str().unwrap().contains(name));
        found.map(|f| f["status"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(status("detected"), ["caught"]);
    assert_eq!(status("unchecked"), ["survived"]);
    assert!(!shared.exists(), "workers built in {}", shared.display());
}
