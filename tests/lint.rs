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
    fn explicit_platform_selection() { validate_case(); }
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

#[test]
fn a_fixed_route_needs_a_fixed_or_recorded_seed() {
    let diagnostics = report(
        lint(
            r#"
use std::time::SystemTime as Clock;
use rand::random as draw;
use tenkei::registry::HistoryRoute as Route;
use tenkei::registry::HistoryRoute::FixedSeed as Fixed;

fn property(recorded: u64) {
    let clock_seed = Clock::now().duration_since(EPOCH).unwrap().as_nanos() as u64;
    let first = Fixed { seed: draw() };
    let second = Route::FixedSeed { seed: clock_seed };
    let fixed = Route::FixedSeed { seed: 42 };
    let replay = Fixed { seed: recorded };
    let random = Route::UnpinnedRandom { observed_seed: draw() };
    let captured = History::generated("recorded seed", draw(), generate);
    {
        let clock_seed = 42;
        let shadow = Route::FixedSeed { seed: clock_seed };
    }
    {
        enum Route { FixedSeed { seed: u64 } }
        let unrelated = Route::FixedSeed { seed: draw() };
    }
}

fn other(draw: fn() -> u64) {
    let route = Fixed { seed: draw() };
}
"#,
            &["--oracle", "oracle.rs"],
        ),
        1,
    );
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0]["rule"], "replayable-seed");
    assert_eq!(diagnostics[0]["line"], 9);
    assert_eq!(diagnostics[1]["rule"], "replayable-seed");
    assert_eq!(diagnostics[1]["line"], 10);
}

#[test]
fn production_probe_form_preserves_the_release_build_and_observation_boundary() {
    let diagnostics = report(
        lint(
            r#"
use tenkei::probe::Probes as Probe;

fn instrument(probe: &mut Probe, unrelated: OtherProbe, name: &str, mut count: usize) {
    #[cfg(any(test, debug_assertions))]
    probe.record("todo#present", count > 0);

    #[cfg(all(debug_assertions, feature = "instrument"))]
    {
        Probe::record(probe, "todo#gone", !items.iter().any(|item| item.present));
    }

    #[cfg(debug_assertions)]
    probe.record(name, true);

    #[cfg(debug_assertions)]
    probe.record("todo#count", { count += 1; count > 0 });

    #[cfg(debug_assertions)]
    wrap(probe.record("todo#wrapped", true));

    #[cfg(any(debug_assertions, feature = "in-release"))]
    probe.record("todo#any", true);

    probe.record("todo#unguarded", true);
    let detached = Probe::record;

    unrelated.record(name, true);
    {
        let probe = unrelated;
        probe.record(name, true);
    }
    if let Some(probe) = unrelated {
        probe.record(name, true);
    }
}
"#,
            &["--production", "oracle.rs"],
        ),
        1,
    );
    let observed: Vec<_> = diagnostics
        .iter()
        .map(|entry| {
            assert_eq!(entry["rule"], "probe-form");
            entry["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(observed, [14, 17, 20, 23, 25, 26]);
}

#[test]
fn tests_cannot_hide_an_empty_or_disabled_registration_or_suppress_the_rules() {
    let diagnostics = report(
        lint(
            r#"
#![allow(oracle::no_disabled)]
#[test]
#[cfg_attr(all(), ignore = "hidden")]
fn conditional() { compare(); }

#[cfg_attr(all(), test)]
fn empty() {}

#[cfg_attr(any(), ignore)]
#[test]
fn enabled() { compare(); }

#[allow(dead_code)]
fn helpers() {}

use proptest::proptest as legacy;
legacy! {}

macro_rules! proptest { () => {} }
proptest! {}
unrelated::quickcheck! {}
"#,
            &["--oracle", "oracle.rs"],
        ),
        1,
    );
    let observed: Vec<_> = diagnostics
        .iter()
        .map(|entry| {
            (
                entry["rule"].as_str().unwrap(),
                entry["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        observed,
        [
            ("no-oracle-disable", 2),
            ("no-disabled", 5),
            ("no-unit-test", 8),
            ("oracle-property-only", 18),
        ]
    );
}

#[test]
fn a_local_function_value_can_shadow_a_model_import() {
    let diagnostics = report(
        lint(
            r#"
use rand::random as seed;
fn model() -> u64 {
    let seed = || 42;
    seed()
}
"#,
            &["--model", "oracle.rs#model"],
        ),
        0,
    );
    assert!(diagnostics.is_empty());
}

#[test]
fn disabled_registrations_are_detected_in_the_test_cfg_context() {
    let diagnostics = report(
        lint(
            r#"
#[test]
#[cfg_attr(test, ignore)]
fn ignored() { compare(); }

#[test]
#[cfg(not(test))]
fn removed() { compare(); }

#[cfg_attr(test, test)]
fn empty() {}

#[test]
#[cfg(all(test, debug_assertions))]
fn debug_test() { compare(); }

#[test]
#[cfg(all(test, not(debug_assertions)))]
fn release_test() { compare(); }
"#,
            &["--oracle", "oracle.rs"],
        ),
        1,
    );
    let observed: Vec<_> = diagnostics
        .iter()
        .map(|entry| {
            (
                entry["rule"].as_str().unwrap(),
                entry["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        observed,
        [("no-disabled", 4), ("no-disabled", 8), ("no-unit-test", 11)]
    );
}

#[test]
fn production_probe_bindings_follow_conditional_scopes() {
    let diagnostics = report(
        lint(
            r#"
use tenkei::probe::Probes;

fn instrument(probe: &mut Probes, mut other: Option<OtherProbe>, name: &str) {
    if let Some(probe) = other.take() && probe.record(name, true) {
        probe.record(name, true);
    } else {
        probe.record(name, true);
    }
    while let Some(probe) = other.take() && probe.record(name, true) {
        probe.record(name, true);
    }
    probe.record(name, true);
}
"#,
            &["--production", "oracle.rs"],
        ),
        1,
    );
    let observed: Vec<_> = diagnostics
        .iter()
        .map(|entry| {
            assert_eq!(entry["rule"], "probe-form");
            entry["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(observed, [8, 13]);
}
