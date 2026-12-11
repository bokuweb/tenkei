use std::{
    fs,
    process::{Command, Output},
};

use serde_json::Value;

fn lint(source: &str, targets: &[&str]) -> Output {
    let workspace = tempfile::tempdir().unwrap();
    fs::write(workspace.path().join("oracle.rs"), source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .arg("lint")
        .args(targets)
        .current_dir(workspace.path())
        .output()
        .unwrap()
}

fn report(output: Output, status: i32) -> Vec<Value> {
    assert_eq!(
        output.status.code(),
        Some(status),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn reports_disabled_oracle_tests_and_raw_registrations() {
    let diagnostics = report(
        lint(
            r#"
#[test]
#[ignore = "slow"]
fn skipped_oracle() {}

#[cfg(all(test, any()))]
mod disabled {
    #[tokio::test]
    async fn hidden_oracle() {}
}

#[cfg(any(test, target_os = "windows"))]
mod guarded {
    #[test]
    fn explicit_platform_selection() {}
}

proptest::proptest! { fn compares_values() {} }

#[quickcheck_macros::quickcheck]
fn bypass() {}
"#,
            &["--oracle", "oracle.rs"],
        ),
        1,
    );
    let actual: Vec<_> = diagnostics
        .iter()
        .map(|entry| {
            (
                entry["rule"].as_str().unwrap(),
                entry["line"].as_u64().unwrap(),
                entry["column"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        actual,
        [
            ("no-disabled", 4, 4),
            ("no-disabled", 9, 14),
            ("oracle-property-only", 18, 1),
            ("oracle-property-only", 20, 3)
        ]
    );
}

#[test]
fn a_model_reports_effects_through_aliases_and_same_module_helpers() {
    let diagnostics = report(
        lint(
            r#"
mod models {
    use std::{env as ambient, time::SystemTime as Clock};

    fn helper() { Clock::now(); }

    fn model() {
        helper();
        self::helper();
        fn not_called() { std::env::vars(); }
        {
            use ambient::var as lookup;
            lookup("SEED");
        }
        tokio::time::sleep_until(deadline());
        rand::rngs::StdRng::seed_from_u64(17);
    }

    fn driver() { std::fs::read("frozen-input"); }
}
"#,
            &["--model", "oracle.rs#models::model"],
        ),
        1,
    );
    let actual: Vec<_> = diagnostics
        .iter()
        .map(|entry| {
            assert_eq!(entry["rule"], "pure-model");
            assert_eq!(entry["file"], "oracle.rs");
            entry["message"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(
        actual,
        [
            "move std::time::SystemTime::now into the driver and pass its result as an observation",
            "move std::env::var into the driver and pass its result as an observation",
            "move tokio::time::sleep_until into the driver and pass its result as an observation",
        ]
    );
}

#[test]
fn a_deterministic_model_and_an_effectful_driver_can_share_a_file() {
    let diagnostics = report(
        lint(
            r#"
fn model(input: u64) -> u64 {
    let rng = rand::rngs::StdRng::seed_from_u64(input);
    oracle_operation(rng)
}

fn driver() {
    std::fs::read("fixture");
    rand::rng();
}

#[test]
fn oracle() {
    tenkei::campaign::replay(input());
}
"#,
            &["--oracle", "oracle.rs", "--model", "oracle.rs#model"],
        ),
        0,
    );
    assert!(diagnostics.is_empty());
}

#[test]
fn fails_on_unknown_models_and_invalid_input() {
    for (source, args) in [
        ("fn known() {}", vec!["--model", "oracle.rs#missing"]),
        ("fn one() {} fn one() {}", vec!["--model", "oracle.rs#one"]),
        ("fn (", vec!["--oracle", "oracle.rs"]),
        ("", vec!["--model", "oracle.rs"]),
        ("", vec!["--oracle"]),
    ] {
        let output = lint(source, &args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}
