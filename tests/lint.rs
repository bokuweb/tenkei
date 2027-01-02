use std::{
    fs,
    process::{Command, Output},
};

use serde_json::Value;

/// Rules that stay silent until `tenkei.toml` sets their level.
const OPT_IN: &str = r#"[lint.rules]
domain-async = "warn"
domain-multiple-options = "warn"
domain-primitive = "warn"
domain-primitive-argument = "warn"
domain-public-field = "warn"
domain-public-setter = "warn"
"#;

fn lint(source: &str, targets: &[&str]) -> Output {
    lint_with("", source, targets)
}

fn lint_with(config: &str, source: &str, targets: &[&str]) -> Output {
    let workspace = tempfile::tempdir().unwrap();
    fs::write(workspace.path().join("tenkei.toml"), config).unwrap();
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
fn time_crate_clock_reads_are_ambient_everywhere() {
    let source = r#"
use tenkei::registry::HistoryRoute::FixedSeed as Fixed;
use time::OffsetDateTime as Stamp;

fn clock() {
    Stamp::now_utc();
    time::OffsetDateTime::now_local();
    time::UtcDateTime::now();
    Stamp::from_unix_timestamp(0);
}

fn seed() {
    let route = Fixed { seed: Stamp::now_utc().unix_timestamp() as u64 };
    let fixed = Fixed { seed: Stamp::from_unix_timestamp(0).unwrap().unix_timestamp() as u64 };
}
"#;
    for (args, rule, lines) in [
        (["--model", "oracle.rs#clock"], "pure-model", vec![6, 7, 8]),
        (
            ["--domain-design", "oracle.rs"],
            "domain-impure",
            vec![6, 7, 8, 13],
        ),
        (["--oracle", "oracle.rs"], "replayable-seed", vec![13]),
    ] {
        let diagnostics = report(lint(source, &args), 1);
        let actual: Vec<_> = diagnostics
            .iter()
            .filter(|entry| entry["rule"] == rule)
            .map(|entry| entry["line"].as_u64().unwrap())
            .collect();
        assert_eq!(actual, lines, "{rule}");
    }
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

#[test]
fn domain_checks_are_opt_in_and_follow_impls_across_files() {
    let source = r#"
#[cfg_attr(feature="wire", derive(core::default::Default), cfg_attr(unix, derive(serde::Deserialize)))]
pub struct Sequence(pub(crate) i32);
struct Label(String);
#[cfg(test)] mod tests { pub struct Fixture(pub i32); }
"#;
    assert!(report(lint(source, &["--production", "oracle.rs"]), 0).is_empty());
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("types")).unwrap();
    fs::write(dir.path().join("types/id.rs"), source).unwrap();
    fs::write(
        dir.path().join("impls.rs"),
        r#"
impl From<i32> for Sequence {}
impl Sequence {
    pub(crate) fn unchecked(x:i32)->Sequence { Self(x) }
    pub fn try_new(x:i32)->Result<Self, Error> { todo!() }
    pub fn clone(&self)->Self { todo!() }
    #[cfg(test)] pub fn fixture()->Self { todo!() }
}
impl From<Label> for String {}
impl Label { pub fn empty()->Self { todo!() } }
"#,
    )
    .unwrap();
    let diagnostics = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain", "."])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        1,
    );
    let rules: Vec<_> = diagnostics
        .iter()
        .map(|d| d["rule"].as_str().unwrap())
        .collect();
    assert_eq!(
        rules,
        [
            "domain-impl",
            "domain-constructor",
            "domain-constructor",
            "domain-derive",
            "domain-derive",
            "domain-private-field"
        ]
    );
}

#[test]
fn deserialize_through_try_from_is_checked_construction() {
    let source = r#"
#[derive(Deserialize)] #[serde(try_from = "u8")] struct Plain(u8);
#[cfg_attr(feature = "wire", derive(serde::Deserialize), serde(rename = "n", try_from = "u8"))] struct Nested(u8);
#[cfg_attr(feature = "wire", derive(Deserialize))]
#[cfg_attr(feature = "wire", serde(try_from = "u8"))] struct Split(u8);
#[derive(Default, Deserialize)] #[serde(try_from = "u8")] struct Defaulted(u8);
#[derive(Deserialize)] #[serde(from = "u8")] struct Infallible(u8);
#[derive(Deserialize)] #[serde(transparent)] struct Transparent(u8);
#[derive(Deserialize)] #[cfg_attr(unix, serde(try_from = "u8"))] struct Sometimes(u8);
"#;
    let actual: Vec<_> = report(lint(source, &["--domain", "oracle.rs"]), 1)
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-derive");
            d["message"].as_str().unwrap().split(' ').take(2).collect()
        })
        .collect::<Vec<String>>();
    assert_eq!(
        actual,
        [
            "Defaulted:derive(Default)",
            "Infallible:derive(Deserialize)",
            "Transparent:derive(Deserialize)",
            "Sometimes:derive(Deserialize)",
        ]
    );
}

#[test]
fn a_handwritten_deserialize_that_can_reject_values_is_checked_construction() {
    let source = r#"
struct Checked(String);
impl<'de> Deserialize<'de> for Checked {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::try_new(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}
struct Ranged(u8);
impl<'de> Deserialize<'de> for Ranged {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Range;
        impl<'de> Visitor<'de> for Range {
            fn visit_u64<E: Error>(self, n: u64) -> Result<Ranged, E> {
                if n > 9 { return Err(E::invalid_value(Unexpected::Unsigned(n), &self)); }
                Ok(Ranged(n as u8))
            }
        }
        d.deserialize_u8(Range)
    }
}
struct Wrapped(String);
impl<'de> Deserialize<'de> for Wrapped {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(Self)
    }
}
"#;
    let ds = report(lint(source, &["--domain", "oracle.rs"]), 1);
    assert_eq!(ds.len(), 1);
    assert_eq!(ds[0]["rule"], "domain-impl");
    assert_eq!(ds[0]["line"], 22);
}

#[test]
fn an_optional_field_beside_a_state_enum_warns_once() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("phase.rs"),
        "enum Phase { Open, Closed }\n#[cfg(test)] enum Fixture { A }",
    )
    .unwrap();
    fs::write(
        dir.path().join("types.rs"),
        r#"struct Case { phase: Phase, closed_by: Option<Actor> }
struct Two { phase: Phase, closed_by: Option<Actor>, closed_at: Option<Time> }
struct Complete { phase: Phase, owner: Actor }
struct Response { status: StatusCode, body: Option<Body> }
struct Other { previous: Phase, note: Option<Note> }
struct Test { state: Fixture, note: Option<Note> }
// tenkei-ignore domain-state-option the reason is optional in every state
struct Ignored { state: Phase, reason: Option<Reason> }
"#,
    )
    .unwrap();
    let ds = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain-design", "."])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        0,
    );
    let actual: Vec<_> = ds
        .iter()
        .map(|d| (d["rule"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        actual,
        [("domain-state-option", 1), ("domain-state-option", 2)]
    );
}

#[test]
fn primitive_fields_only_warn_and_ignore_is_rule_and_line_specific() {
    let diagnostics = report(
        lint_with(
            OPT_IN,
            r#"struct Label(String);
struct Draft {
    // tenkei-ignore domain-primitive legacy representation
    id: u64,
    title: Option<Box<std::string::String>>,
}
enum State<'a> { Ready(Label), Rejected(&'a str), #[cfg(test)] Fixture(bool) }
// tenkei-ignore domain-private-field
pub struct Count(pub i32);
"#,
            &["--domain", "oracle.rs"],
        ),
        0,
    );
    let lines: Vec<_> = diagnostics
        .iter()
        .map(|d| {
            assert_eq!(d["level"], "warning");
            assert_eq!(d["rule"], "domain-primitive");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [5, 7, 9]);
}

#[test]
fn only_standalone_comments_suppress_existing_rust_rules() {
    let diagnostics = report(
        lint(
            r##"fn model() {
    // tenkei-ignore pure-model
    std::env::vars();
    let _ = r#"
// tenkei-ignore pure-model
"#; std::env::vars();
    /*
// tenkei-ignore pure-model
    */ std::env::vars();
    std::env::vars(); // tenkei-ignore pure-model
    std::env::vars();
}"##,
            &["--model", "oracle.rs#model"],
        ),
        1,
    );
    let lines: Vec<_> = diagnostics
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [6, 9, 10, 11]);
}

#[test]
fn domain_dependencies_include_build_and_target_but_skip_dev() {
    let diagnostics = report(
        lint(
            r#"[package]
name="domain"
[dependencies]
# tenkei-ignore domain-dependency
allowed="1"
alias={package="actual",optional=true,version="1"}
[build-dependencies]
generator.workspace=true
[target.'cfg(unix)'.dependencies.extra]
version="1"
[dev-dependencies]
serde="1"
"#,
            &["--domain-deps", "oracle.rs"],
        ),
        1,
    );
    let lines: Vec<_> = diagnostics
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-dependency");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [6, 8, 9]);
}

#[test]
fn clippy_checks_enum_wildcards_and_respects_line_exclusions() {
    if !Command::new("cargo")
        .args(["clippy", "--version"])
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='domain'\nedition='2024'\n[lib]\npath='lib.rs'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        r#"#![deny(clippy::wildcard_enum_match_arm)]
pub enum E { A, B, C }
pub fn f(e: E) -> bool {
    match e { E::A => true,
        // tenkei-ignore domain-wildcard
        _ => false }
}
pub fn g(e: E) -> bool {
    match e { E::B => true,
        _ => false }
}
"#,
    )
    .unwrap();
    let diagnostics = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain-clippy", "Cargo.toml"])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        1,
    );
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["rule"], "domain-wildcard");
    assert_eq!(diagnostics[0]["line"], 10);
}

#[test]
fn domain_design_warnings_are_separate_and_suppressible() {
    let source = r#"type UserId = u64;
struct Draft {
    pub(crate) name: Name,
    saved: Option<Time>,
    deleted: std::option::Option<Time>,
}
impl Draft {
    pub fn set_name(&mut self, name: Name) {}
    fn set_private(&mut self, name: Name) {}
    pub async fn submit(&self, id: &str) -> Result<(), String> { send().await }
}
// tenkei-ignore domain-primitive-alias external identifier
type External = String;
struct One { one: Option<Name>, #[cfg(test)] extra: Option<Name> }
pub trait Service { fn get(key: UserId) -> Result<Name, &'static str>; }
fn private(x: bool) -> Result<(), ()> { Ok(()) }
#[cfg(test)] mod fixtures { pub async fn f(x: String) {} }
"#;
    assert!(report(lint(source, &["--domain", "oracle.rs"]), 0).is_empty());
    let rules = |config| -> Vec<_> {
        report(
            lint_with(config, source, &["--domain-design", "oracle.rs"]),
            0,
        )
        .iter()
        .map(|d| {
            assert_eq!(d["level"], "warning");
            (
                d["rule"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect()
    };
    let expected = |rules: &[(&str, u64)]| -> Vec<_> {
        rules.iter().map(|(r, l)| (r.to_string(), *l)).collect()
    };
    assert_eq!(
        rules(""),
        expected(&[
            ("domain-primitive-alias", 1),
            ("domain-string-error", 10),
            ("domain-string-error", 15),
        ])
    );
    assert_eq!(
        rules(OPT_IN),
        expected(&[
            ("domain-primitive-alias", 1),
            ("domain-multiple-options", 2),
            ("domain-public-field", 3),
            ("domain-public-setter", 8),
            ("domain-async", 10),
            ("domain-primitive-argument", 10),
            ("domain-string-error", 10),
            ("domain-string-error", 15),
        ])
    );
}

#[test]
fn domain_design_finds_mutable_newtype_access_across_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("types.rs"),
        "struct Label(String); struct Other(Label);",
    )
    .unwrap();
    fs::write(
        dir.path().join("methods.rs"),
        r#"impl std::ops::DerefMut for Label {}
impl AsMut<str> for Label {}
impl std::borrow::BorrowMut<str> for Label {}
impl Label {
    pub fn raw(&mut self) -> &mut String { &mut self.0 }
    pub fn view(&self) -> &str { &self.0 }
    fn private(&mut self) -> &mut String { &mut self.0 }
    // tenkei-ignore domain-mutable-access
    pub fn exempt(&mut self) -> &mut str { &mut self.0 }
}
impl AsMut<Label> for Other {}
#[cfg(test)] impl Label { pub fn test(&mut self) -> &mut String { todo!() } }
"#,
    )
    .unwrap();
    let ds = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain-design", "."])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        1,
    );
    let lines: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-mutable-access");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [1, 2, 3, 5]);
}

#[test]
fn domain_design_checks_effects_in_functions_and_methods_with_scoped_imports() {
    let ds = report(
        lint(
            r#"use std::time::SystemTime as Clock;
use std::env::vars as read;
fn helper() { Clock::now(); }
fn shadow(read: fn()) { read(); }
mod child {
    fn pure() { read(); }
    fn io() { use std::fs as disk; disk::read("x"); }
}
impl Service {
    fn run(&self) {
        read();
        rand::rng();
        tokio::net::TcpListener::bind(addr);
        // tenkei-ignore domain-impure
        std::env::var("ALLOW");
        #[cfg(test)] std::env::var("TEST");
    }
}
#[test] fn fixture() { Clock::now(); }
"#,
            &["--domain-design", "oracle.rs"],
        ),
        1,
    );
    let lines: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-impure");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [3, 7, 11, 12, 13]);
}

#[test]
fn warns_about_writes_before_failure_but_not_fallible_rhs_or_closures() {
    let source = r#"impl Order {
    fn pay(&mut self) -> Result<(), Failure> {
        self.state = State::Paid;
        let receipt = charge()?;
        Ok(())
    }
    fn cancel(&mut self) -> Result<(), Failure> {
        self.count += 1;
        if expired() { return Err(Failure); }
        Ok(())
    }
    fn reset(&mut self) -> Result<(), Failure> {
        *self = initial();
        Err(Failure)
    }
    fn safe(&mut self) -> Result<(), Failure> {
        self.state = validate()?;
        let later = || { nested()?; Ok(()) };
        let future = async { return Err(Failure); };
        Ok(())
    }
    fn allowed(&mut self) -> Result<(), Failure> {
        // tenkei-ignore domain-mutation-before-error keep attempt count
        self.attempts += 1;
        retry()?;
        Ok(())
    }
    fn owned(mut self) -> Result<Self, Failure> {
        self.count += 1;
        validate()?;
        Ok(self)
    }
    fn test_only(&mut self) -> Result<(), Failure> {
        #[cfg(test)] self.attempts += 1;
        check()?;
        self.state = initial();
        #[cfg(test)] check()?;
        Ok(())
    }
}"#;
    let ds = report(lint(source, &["--domain-design", "oracle.rs"]), 0);
    let lines: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-mutation-before-error");
            assert_eq!(d["level"], "warning");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [3, 8, 13]);
}

#[test]
fn unchecked_try_from_is_limited_to_direct_wrapping_with_fallible_error() {
    let source = r#"struct Count(u32);
impl TryFrom<u32> for Count {
    type Error = Invalid;
    fn try_from(x:u32) -> Result<Self, Invalid> { Ok(Self(x)) }
}
struct Name { value: String }
impl std::convert::TryFrom<String> for Name {
    type Error = Invalid;
    fn try_from(value:String) -> Result<Self, Invalid> { return Ok(Name { value }); }
}
struct Checked(u32);
impl TryFrom<u32> for Checked {
    type Error = Invalid;
    fn try_from(x:u32) -> Result<Self, Invalid> { validate(x)?; Ok(Self(x)) }
}
struct Id(u32);
impl TryFrom<u32> for Id {
    type Error = std::convert::Infallible;
    fn try_from(x:u32) -> Result<Self, Self::Error> { Ok(Self(x)) }
}
struct Data(Other);
impl TryFrom<Other> for Data {
    type Error = Invalid;
    fn try_from(x:Other) -> Result<Self, Invalid> { Ok(Self(x)) }
}"#;
    let ds = report(lint(source, &["--domain-design", "oracle.rs"]), 0);
    let lines: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unchecked-try-from");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [4, 9]);
}

#[test]
fn erased_errors_are_reported_only_on_public_results() {
    let source = r#"use anyhow::Result as AnyResult;
use eyre::Report;
pub fn load() -> AnyResult<Order> { todo!() }
pub trait Store { fn save(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>>; }
pub(crate) fn run() -> Result<(), Report> { todo!() }
pub fn typed() -> anyhow::Result<(), SaveError> { todo!() }
fn internal() -> anyhow::Result<()> { todo!() }
pub fn concrete() -> Result<(), Box<SaveError>> { todo!() }
// tenkei-ignore domain-erased-error compatibility
pub fn legacy() -> Result<(), anyhow::Error> { todo!() }
"#;
    let ds = report(lint(source, &["--domain-design", "oracle.rs"]), 0);
    let lines: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-erased-error");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, [3, 4, 5]);
}

#[test]
fn design_checks_event_fields_adjacent_parameters_and_discarded_results() {
    let source = r#"struct OrderEvent {
    kind: String,
    items: Option<Vec<Item>>,
    note: Option<Note>,
    #[cfg(test)] command: String,
}
enum Message<'a> {
    Start { command_type: &'a str },
    Batch(Option<std::collections::BTreeSet<Id>>),
    #[cfg(test)] Test(Option<Vec<Item>>),
}
impl Order {
    pub fn transfer(&mut self, from: AccountId, to: AccountId, amount: Amount) {
        self.state = State::Moving;
        let _ = self.validate();
        validate_owner(from).is_ok();
        // tenkei-ignore domain-transition-bypass explicit recovery
        self.status = Status::Reset;
        if self.validate().is_err() { return; }
        self.status = transition();
        #[cfg(test)] validate_test();
    }
    fn internal(&mut self, a: Id, b: Id) { self.state = State::New; }
}
pub fn checked(a: Id<Src>, b: Id<Dst>) -> Result<(), Invalid> {
    validate(a)?;
    validate(b)
}
"#;
    let ds = report(lint(source, &["--domain-design", "oracle.rs"]), 0);
    let actual: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["level"], "warning");
            (d["rule"].as_str().unwrap(), d["line"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(
        actual,
        [
            ("domain-untyped-event", 2),
            ("domain-optional-collection", 3),
            ("domain-untyped-event", 8),
            ("domain-optional-collection", 9),
            ("domain-swappable-arguments", 13),
            ("domain-transition-bypass", 14),
            ("domain-validation-discarded", 15),
            ("domain-validation-discarded", 16),
        ]
    );
}

#[test]
fn ignore_diagnostics_are_scoped_to_requested_rules_and_combined_across_models() {
    let source = r##"// tenkei-ignore pure-model
fn first() { std::env::vars(); }
// tenkei-ignore pure-model
fn second() {}
// tenkei-ignore domain-primitive
struct Draft { id: Id }
  // tenkei-ignore pure-modle
fn other() {}
// tenkei-ignore
const COMMENT: &str = r#"
// tenkei-ignore fake
"#;
// tenkei-ignore unknown-rule
// tenkei-ignore legacy-custom-rule
fn legacy() {}
"##;
    let ds = report(
        lint(
            source,
            &["--model", "oracle.rs#first", "--model", "oracle.rs#second"],
        ),
        0,
    );
    let actual: Vec<_> = ds
        .iter()
        .map(|d| (d["rule"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        actual,
        [
            ("unused-ignore", 3),
            ("unknown-rule", 7),
            ("unknown-rule", 9)
        ]
    );
    assert_eq!(ds[1]["column"], 3);
}

#[test]
fn dependency_ignore_checks_skip_toml_strings() {
    let source = r#"[package]
name="domain"
description="""
# tenkei-ignore typo
"""
# tenkei-ignore domain-dependency
[dependencies]
# tenkei-ignore domain-dependency
shared="1"
# tenkei-ignore another-typo
"#;
    let ds = report(lint(source, &["--domain-deps", "oracle.rs"]), 0);
    assert_eq!(ds.len(), 2);
    assert_eq!(ds[0]["rule"], "unused-ignore");
    assert_eq!(ds[0]["line"], 6);
    assert_eq!(ds[1]["rule"], "unknown-rule");
    assert_eq!(ds[1]["line"], 10);
}

#[test]
fn config_adjusts_levels_without_enabling_unrequested_targets() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("domain.rs"),
        r#"struct Draft {
    // tenkei-ignore domain-public-field
    pub id: Id,
    items: Option<Vec<Item>>,
    count: u32,
}
fn io() { std::env::vars(); }
// tenkei-ignore domain-async
fn sync() {}
"#,
    )
    .unwrap();
    let run = |rules: &str| {
        fs::write(
            dir.path().join("tenkei.toml"),
            format!("[lint.rules]\n{rules}"),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain-design", "domain.rs"])
            .current_dir(dir.path())
            .output()
            .unwrap()
    };
    let rules = r#"domain-impure="warn"
domain-public-field="off"
domain-primitive="deny"
unused-ignore="off"
"#;
    let ds = report(run(rules), 0);
    assert_eq!(ds.len(), 2);
    assert_eq!(ds[1]["rule"], "domain-impure");
    assert_eq!(ds[1]["level"], "warning");
    let ds = report(run(&format!("{rules}domain-optional-collection='deny'")), 1);
    assert_eq!(ds[0]["rule"], "domain-optional-collection");
    assert!(ds[0].get("level").is_none());
    for invalid in [
        "domain-typo='off'",
        "domain-impure='allow'",
        "domain-async=true",
    ] {
        let out = run(invalid);
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("tenkei.toml"));
    }
}

const ORDERS: &str = r#"[lint.state-tables.orders]
writers = ["src/store.rs"]
guards = ["state", "version"]
"#;

fn persistence(config: &str, store: &str, other: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("tenkei.toml"), config).unwrap();
    fs::write(dir.path().join("src/store.rs"), store).unwrap();
    fs::write(dir.path().join("src/other.rs"), other).unwrap();
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["lint", "--domain-persistence", "./src"])
        .current_dir(dir.path())
        .output()
        .unwrap()
}

fn sql(statement: &str) -> String {
    format!("fn run(db: &Db) {{ check(db.execute(r#\"{statement}\"#)); }}")
}

#[test]
fn state_table_conflicts_use_the_declared_key() {
    let config = format!("{ORDERS}conflict-key = ['tenant_id', 'id', 'version']\n");
    for statement in [
        "INSERT INTO orders VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
        "WITH saved AS (INSERT INTO app.orders SELECT * FROM draft ON CONFLICT (id, version) DO NOTHING RETURNING *) SELECT * FROM saved",
        "INSERT INTO orders VALUES (?) ON CONFLICT (tenant_id, id, id) DO NOTHING",
        "INSERT INTO orders VALUES (?) ON CONFLICT (tenant_id, id, version, state) DO NOTHING",
        "INSERT INTO orders VALUES (?) ON CONFLICT ON CONSTRAINT other_key DO NOTHING",
        "INSERT INTO orders VALUES (?) ON CONFLICT (lower(id), version, tenant_id) DO NOTHING",
        "INSERT INTO orders VALUES (?) ON CONFLICT (id) DO UPDATE SET state = $1 WHERE state = $2 AND version = $3",
    ] {
        let ds = report(persistence(&config, &sql(statement), ""), 1);
        assert_eq!(ds.len(), 1, "{statement}: {ds:#?}");
        assert_eq!(ds[0]["rule"], "domain-conflict-key");
        assert!(
            ds[0]["message"]
                .as_str()
                .unwrap()
                .contains("tenant_id, id, version")
        );
    }
    for statement in [
        r#"INSERT INTO app."orders" AS o VALUES (?) On /* target */ Conflict ("ID", version, TENANT_ID) DO NOTHING"#,
        "INSERT INTO orders VALUES (?) ON CONFLICT (tenant_id, id, version) WHERE active DO NOTHING",
        "INSERT INTO orders VALUES ('ON CONFLICT DO NOTHING')",
        "INSERT INTO other SELECT * FROM orders ON CONFLICT DO NOTHING",
        "INSERT INTO orders VALUES (?); INSERT INTO other VALUES (?) ON CONFLICT DO NOTHING",
    ] {
        assert!(report(persistence(&config, &sql(statement), ""), 0).is_empty());
    }
    let source = r#"fn run() { sqlx::query!("INSERT INTO orders " + "VALUES (?) ON CONFLICT DO NOTHING"); }"#;
    assert_eq!(report(persistence(&config, source, ""), 1).len(), 1);
    assert!(report(persistence(ORDERS, source, ""), 0).is_empty());
    let warn = format!("[lint.rules]\ndomain-conflict-key = 'warn'\n{config}");
    assert_eq!(
        report(persistence(&warn, source, ""), 0)[0]["level"],
        "warning"
    );
    for value in ["'all'", "[]", "['']", "['id','ID']", "['id', true]"] {
        let invalid = format!("{ORDERS}conflict-key = {value}\n");
        assert_eq!(persistence(&invalid, "", "").status.code(), Some(2));
    }
}

#[test]
fn state_table_can_require_handling_all_unique_conflicts() {
    let config = format!("{ORDERS}conflict-key = 'any'\n");
    for clause in [
        "ON CONFLICT (id) DO NOTHING",
        "ON CONFLICT ON CONSTRAINT pk DO NOTHING",
        "ON CONFLICT (id) DO UPDATE SET state = 1",
    ] {
        let source = sql(&format!("INSERT INTO orders VALUES (?) {clause}"));
        let ds = report(persistence(&config, &source, ""), 1);
        assert!(ds.iter().any(|d| d["rule"] == "domain-conflict-key"));
    }
    let source = sql("INSERT INTO orders VALUES (?) ON CONFLICT DO NOTHING RETURNING id");
    assert!(report(persistence(&config, &source, ""), 0).is_empty());
}

#[test]
fn state_table_updates_are_limited_to_writers() {
    let update =
        "UPDATE orders SET state = 'paid' WHERE id = $1 AND state = 'draft' AND version = $2";
    let ds = report(persistence(ORDERS, &sql(update), &sql(update)), 1);
    assert_eq!(ds.len(), 1, "{ds:#?}");
    assert_eq!(ds[0]["rule"], "domain-persistence-bypass");
    assert_eq!(ds[0]["file"], "./src/other.rs");

    let ignored = format!(
        "fn run(db: &Db) {{\n    // tenkei-ignore domain-persistence-bypass one-off repair\n    check(db.execute(\"{update}\"));\n}}"
    );
    assert!(report(persistence(ORDERS, "", &ignored), 0).is_empty());

    // A directory covers the files below it.
    let config = ORDERS.replace("src/store.rs", "src");
    assert!(report(persistence(&config, "", &sql(update)), 0).is_empty());
}

#[test]
fn state_table_updates_need_every_guard_to_hold() {
    for guarded in [
        "UPDATE orders SET state = 'paid' WHERE state = 'draft' AND version = $1",
        "update only public.\"orders\" as o set state = 'paid' where (o.state in ('draft', 'held')) and $1 = o.version returning *",
        "UPDATE orders SET note = 'a;b OR c' WHERE state = 'draft' /* OR */ AND version = ? -- OR 1 = 1",
        "UPDATE orders SET state = 'paid' WHERE state::text = ANY($1) AND version = $2::bigint AND (a = 1 OR b = 2)",
        "UPDATE orders o SET state = e.next FROM expected e WHERE o.state = e.state AND o.version = e.version",
        "WITH x AS (SELECT 1 FOR UPDATE) UPDATE orders SET state = {} WHERE state = {} AND version = {v}",
        "INSERT INTO orders (id) VALUES ($1) ON CONFLICT (id) DO UPDATE SET state = 'paid' WHERE orders.state = 'draft' AND orders.version = $2",
        "UPDATE orders SET state = 'paid' WHERE state = 'draft' AND version = ",
        "UPDATE orders SET state = 'paid' WHERE id = $3 AND (state, version) = ($1, $2)",
        "UPDATE orders SET state = 'paid' WHERE (id, state, version) IN (($1, $2, $3))",
        "UPDATE orders SET state = 'paid' WHERE state == ?1 && version == :version",
        "UPDATE orders o SET state = 'paid' WHERE o.state IS NULL AND version IS NOT DISTINCT FROM $1",
        // These are not updates of the declared table.
        "INSERT INTO stats (n) SELECT count(*) FROM orders ON CONFLICT (day) DO UPDATE SET n = excluded.n",
        "INSERT INTO stats (n) SELECT count(*) FROM orders ON DUPLICATE KEY UPDATE n = VALUES(n)",
        "UPDATE items i JOIN orders o ON o.id = i.order_id SET i.price = ?, i.tax = ? WHERE o.id = ?",
        "UPDATE order_items SET count = 1",
        "SELECT * FROM orders FOR UPDATE",
        "INSERT INTO orders (id) VALUES ($1)",
        "CREATE TABLE items (id int REFERENCES orders ON UPDATE SET NULL)",
        "Failed to update orders because the set is empty",
    ] {
        let ds = report(persistence(ORDERS, &sql(guarded), ""), 0);
        assert!(ds.is_empty(), "{guarded}: {ds:#?}");
    }
    for (unguarded, missing) in [
        (
            "UPDATE orders o SET a = 1 FROM (SELECT * FROM orders WHERE id = $1) c WHERE o.state = c.state AND o.version = c.version",
            "state, version",
        ),
        (
            "WITH c AS (SELECT * FROM orders) UPDATE orders SET a = 1 FROM c WHERE orders.state = c.state AND orders.version = $1",
            "state",
        ),
        (
            "UPDATE orders o SET a = 1 FROM orders c WHERE o.state = $1 AND o.version = c.version",
            "version",
        ),
        (
            "UPDATE orders SET a = 1 WHERE state = COALESCE($1, state) AND version = version + 0",
            "state, version",
        ),
        (
            "UPDATE orders SET a = 1 WHERE state = 'draft' AND version = ? || urgent",
            "state, version",
        ),
        (
            "UPDATE items i JOIN orders o ON o.id = i.order_id SET i.price = ?, o.state = ? WHERE o.version = ?",
            "state",
        ),
        (
            "UPDATE orders SET state = 'paid', version = 2 WHERE id = $1",
            "state, version",
        ),
        ("UPDATE orders SET state = 'paid'", "state, version"),
        (
            "UPDATE orders SET a = 1 WHERE state IS NOT NULL AND version IS DISTINCT FROM $1",
            "state, version",
        ),
        (
            "UPDATE orders SET state = 'paid' WHERE state = 'draft'",
            "version",
        ),
        (
            "UPDATE orders SET state = 'paid' WHERE state = 'draft' AND version = $1 OR id = $2",
            "state, version",
        ),
        (
            "UPDATE orders SET state = 'paid' WHERE NOT (state = 'draft') AND version = $1",
            "state",
        ),
        (
            "UPDATE orders SET state = 'paid' WHERE state NOT IN ('sent') AND version >= $1",
            "state, version",
        ),
        (
            "UPDATE orders SET state = 'paid' WHERE state = orders.state AND version = $1",
            "state",
        ),
        (
            "UPDATE orders SET state = 'paid' WHERE state = 'draft' AND version = (SELECT version FROM orders WHERE id = $1)",
            "version",
        ),
        (
            "UPDATE orders o SET state = 'paid' FROM jobs j WHERE o.state = 'draft' AND j.version = $1",
            "version",
        ),
        (
            "UPDATE OR IGNORE orders SET state = 'paid' WHERE version = $1",
            "state",
        ),
        (
            "INSERT INTO orders (id) VALUES ($1) ON CONFLICT (id) DO UPDATE SET state = EXCLUDED.state",
            "state, version",
        ),
        (
            "INSERT INTO orders (id) VALUES (?) ON DUPLICATE KEY UPDATE state = VALUES(state)",
            "state, version",
        ),
        (
            "SELECT 1; WITH x AS (UPDATE orders SET a = 1 WHERE version = 1 RETURNING id) SELECT * FROM x",
            "state",
        ),
    ] {
        let ds = report(persistence(ORDERS, &sql(unguarded), ""), 1);
        assert_eq!(ds.len(), 1, "{unguarded}: {ds:#?}");
        assert_eq!(ds[0]["rule"], "domain-unguarded-update");
        let message = ds[0]["message"].as_str().unwrap();
        assert!(
            message.ends_with(&format!(": {missing}")),
            "{unguarded}: {message}"
        );
    }
}

#[test]
fn state_table_updates_are_found_in_macros_and_constants_but_not_tests_or_docs() {
    let ds = report(
        persistence(
            ORDERS,
            r#"
const SQL: &str = "UPDATE orders SET state = 'paid'";
fn run() {
    sqlx::query!("UPDATE orders SET state = $1", next);
    sqlx::query!("UPDATE orders " + "SET state = $1", next);
    let sql = concat!("UPDATE orders SET state = $1 ", "WHERE state = $2 AND version = $3");
    let sql = concat!("UPDATE orders ", "SET state = $1");
    let sql = format!(concat!("UPDATE orders ", "SET state = {}"), next);
}
#[tokio::test]
async fn database() { run("UPDATE orders SET state = 'paid'"); }
/// UPDATE orders SET state = 'documented'
#[test]
fn fixture() { run("UPDATE orders SET state = 'paid'"); }
#[cfg(test)]
mod tests { const SQL: &str = "UPDATE orders SET state = 'paid'"; }
"#,
            "",
        ),
        1,
    );
    let lines: Vec<_> = ds.iter().map(|d| d["line"].as_u64().unwrap()).collect();
    assert_eq!(lines, [2, 4, 5, 7, 8]);
}

#[test]
fn state_table_checks_reject_missing_or_invalid_configuration() {
    for config in [
        "",
        "[lint.state-tables]",
        "[lint.state-tables.orders]\nguards = ['version']",
        "[lint.state-tables.orders]\nwriters = ['src/store.rs']\nguards = []",
        "[lint.state-tables.orders]\nwriters = ['src/store.rs']\nguards = [1]",
        "[lint.state-tables.orders]\nwriters = ['src/missing.rs']\nguards = ['version']",
        "[lint.state-tables.'public.orders']\nwriters = ['src/store.rs']\nguards = ['version']",
        "[lint.state-tables.orders]\nwriters = []\nguards = ['version']\nguard = 'state'",
        "[lint.state-table.orders]\nwriters = []\nguards = ['version']",
    ] {
        let out = persistence(config, "", "");
        assert_eq!(out.status.code(), Some(2), "{config}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("tenkei.toml"),
            "{config}"
        );
    }
    let config = format!("[lint.rules]\ndomain-unguarded-update = 'warn'\n{ORDERS}");
    let ds = report(
        persistence(&config, &sql("UPDATE orders SET state = 1"), ""),
        0,
    );
    assert_eq!(ds[0]["level"], "warning");
}

/// Lines where `rule` fires, asserting that nothing else does.
fn lines(source: &str, target: &str, rule: &str, status: i32) -> Vec<u64> {
    report(lint(source, &[target, "oracle.rs"]), status)
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], rule, "{d:#?}");
            d["line"].as_u64().unwrap()
        })
        .collect()
}

/// Lines that end with the `// BAD` marker.
fn marked(source: &str) -> Vec<u64> {
    (1..)
        .zip(source.lines())
        .filter(|(_, line)| line.ends_with("// BAD"))
        .map(|(n, _)| n)
        .collect()
}

#[test]
fn partial_updates_are_followed_through_branches_loops_and_collections() {
    let source = r#"struct Order { items: Vec<Item>, lines: HashMap<Id, Line>, seen: HashSet<Id>, inner: Inner, pending: Option<Id>, repo: Repo }
struct Inner { log: Vec<Item> }
impl Order {
    fn push(&mut self, x: Item) -> Result<(), E> {
        self.items.push(x); // BAD
        self.check()?;
        Ok(())
    }
    fn deep(&mut self, x: Item) -> Result<(), E> {
        self.inner.log.push(x); // BAD
        self.check()?;
        Ok(())
    }
    fn repeated(&mut self, xs: Vec<Item>) -> Result<(), E> {
        for x in xs {
            self.total += x.price()?; // BAD
        }
        Ok(())
    }
    fn drained(&mut self, ids: Vec<Id>) -> Result<(), E> {
        for id in ids {
            self.lines.remove(&id).ok_or(E::Missing)?; // BAD
        }
        Ok(())
    }
    fn let_else(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        let Some(x) = self.next else { return Err(E::Bad) };
        Ok(())
    }
    fn macros(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        ensure!(self.n < 3, "limit");
        Ok(())
    }
    fn bail(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        if self.n > 3 { bail!("limit"); }
        Ok(())
    }
    fn tail(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        if self.n > 3 { Err(E::Bad) } else { Ok(()) }
    }
    fn delegated(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        self.check()
    }
    fn branch(&mut self) -> Result<(), E> {
        if self.open {
            self.n += 1; // BAD
        }
        self.check()?;
        Ok(())
    }
    fn arm(&mut self) -> Result<(), E> {
        match self.state {
            State::Draft => {
                self.state = State::Paid; // BAD
                charge()?;
                Ok(())
            }
            _ => Err(E::Bad),
        }
    }
    fn borrowed(&mut self, id: Id) -> Result<(), E> {
        let line = self.lines.get_mut(&id).ok_or(E::Missing)?;
        line.count -= 1; // BAD
        charge()?;
        Ok(())
    }
    fn taken(&mut self) -> Result<(), E> {
        let items = std::mem::take(&mut self.items); // BAD
        charge()?;
        self.items = items;
        Ok(())
    }
    fn handled_elsewhere(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        self.check().map_err(|e| { self.failures += 1; e })?;
        Ok(())
    }
    fn leaves_loop(&mut self) -> Result<(), E> {
        loop {
            if self.done { self.n = 1; break; } // BAD
        }
        self.check()?;
        Ok(())
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn updates_that_cannot_precede_an_error_are_not_reported() {
    let source = r#"struct Order { items: Vec<Item>, lines: HashMap<Id, Line>, seen: HashSet<Id>, repo: Repo, pending: Option<Id> }
impl SerializeSeq for Order {
    fn serialize_element(&mut self, x: &Item) -> Result<(), E> { self.n += 1; x.serialize(self) }
}
impl Order {
    fn exclusive(&mut self) -> Result<(), E> {
        if self.open { self.n += 1; return Ok(()); }
        self.check()?;
        Ok(())
    }
    fn siblings(&mut self) -> Result<(), E> {
        match self.kind { Kind::A => self.n += 1, Kind::B => self.check()? }
        Ok(())
    }
    fn records_failure(&mut self) -> Result<(), E> {
        if self.expired() {
            self.failed = true;
            return Err(E::Expired);
        }
        Ok(())
    }
    fn rolls_back(&mut self, x: Item) -> Result<(), E> {
        self.items.push(x);
        if let Err(e) = self.check() {
            self.items.pop();
            return Err(e);
        }
        Ok(())
    }
    fn handles(&mut self) -> Result<(), E> {
        self.n += 1;
        self.check().map_err(|e| { self.n -= 1; e })?;
        Ok(())
    }
    fn replaces(&mut self) -> Result<(), E> {
        let old = std::mem::replace(&mut self.n, 3);
        if let Err(e) = self.check() { self.n = old; return Err(e); }
        Ok(())
    }
    fn restores(&mut self) -> Result<(), E> {
        let before = self.clone();
        self.inner.n += 1;
        if let Err(e) = self.check() { *self = before; return Err(e); }
        Ok(())
    }
    fn removes(&mut self, id: Id) -> Result<Line, E> {
        self.lines.remove(&id).ok_or(E::Missing)
    }
    fn duplicate(&mut self, id: Id) -> Result<(), E> {
        if !self.seen.insert(id) { return Err(E::Duplicate); }
        Ok(())
    }
    fn port(&mut self, x: Item) -> Result<(), E> {
        self.repo.insert(x);
        self.check()?;
        Ok(())
    }
    fn stops(&mut self) -> Result<(), E> {
        for x in self.list() {
            if x.last { self.n = 1; return Ok(()); }
            x.check()?;
        }
        Ok(())
    }
    fn local(&mut self) -> Result<(), E> {
        let mut line = self.lines.get(&id).cloned().ok_or(E::Missing)?;
        line.count -= 1;
        charge()?;
        Ok(())
    }
    fn consumes(&mut self) -> Result<(), E> {
        let id = self.pending.take();
        charge(id)?;
        Ok(())
    }
    fn panics(&mut self) -> Result<(), E> {
        if self.broken { self.n = 1; unreachable!(); }
        self.check()?;
        Ok(())
    }
}
"#;
    assert!(report(lint(source, &["--domain-design", "oracle.rs"]), 0).is_empty());
}

#[test]
fn a_transition_that_inspects_the_current_state_is_not_a_bypass() {
    let source = r#"impl Order {
    pub fn guarded(&mut self) -> Result<(), E> {
        if self.state != State::Draft { return Err(E::Bad); }
        self.state = State::Paid;
        Ok(())
    }
    pub fn matched(&mut self) {
        match self.state { State::Draft => self.state = State::Paid, _ => {} }
    }
    pub fn tested(&mut self) {
        if matches!(self.phase, Phase::New) { self.phase = Phase::Old; }
    }
    pub fn checked(&mut self) -> Result<(), E> {
        self.ensure_draft()?;
        self.state = State::Paid;
        Ok(())
    }
    pub fn asserted(&mut self) {
        assert_eq!(self.state, State::Draft);
        self.state = State::Paid;
    }
    pub fn predicate(&mut self) {
        if !self.can_pay() { return; }
        self.state = State::Paid;
    }
    pub fn local_copy(&mut self) -> Result<(), E> {
        let now = self.state.clone();
        if now != State::Draft { return Err(E::Bad); }
        self.state = State::Paid;
        Ok(())
    }
    pub fn other_copy(&mut self) -> Result<(), E> {
        let now = self.kind;
        if matches!(now, Kind::A) { return Err(E::Bad); }
        self.state = State::Paid; // BAD
        Ok(())
    }
    pub fn unguarded(&mut self) {
        self.phase = Phase::Old; // BAD
    }
    pub fn unrelated(&mut self) {
        if self.verbose() { log(); }
        self.state = State::Paid; // BAD
    }
    pub fn other_field(&mut self) {
        if self.status == Status::Open { return; }
        self.state = State::Paid; // BAD
    }
    pub fn copied(&mut self) {
        let before = self.state;
        self.state = State::Paid; // BAD
    }
    pub fn too_late(&mut self) {
        self.state = State::Paid; // BAD
        if self.state == State::Draft { return; }
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-transition-bypass", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn effects_are_found_in_function_values_macros_and_id_generators() {
    let body = r#"
    let a = known.unwrap_or_else(Utc::now); // BAD
    let b = Uuid::new_v4(); // BAD
    let c = format!("{}", Utc::now()); // BAD
    let d = vec![(1, uuid::Uuid::now_v7())]; // BAD
    let e = json!({ "at": Utc::now() }); // BAD
    let f = rand::rngs::StdRng::from_os_rng(); // BAD
    let g = Uuid::from_u128(1);
    let h = quote! { Utc::now() };
    let i = match given { Some(vars) => vars, None => 0 };
    if let Some(vars) = given { keep(vars); }
    for vars in list { keep(vars); }
    let j = stringify!(Utc::now());
"#;
    let source = format!(
        "use chrono::Utc;
use std::env::vars;
use uuid::Uuid;
fn model() {{{body}}}
"
    );
    let found = lines(&source, "--domain-design", "domain-impure", 1);
    assert_eq!(found, marked(&source));
    let model = report(lint(&source, &["--model", "oracle.rs#model"]), 1);
    let found: Vec<_> = model.iter().map(|d| d["line"].as_u64().unwrap()).collect();
    assert_eq!(found, marked(&source));

    let helper = "fn step(x: u64) -> u64 { std::env::vars(); x }
fn model() { list.map(step); check!(step(1)); }";
    assert_eq!(
        report(lint(helper, &["--model", "oracle.rs#model"]), 1).len(),
        1
    );
}

#[test]
fn arguments_passed_in_each_others_place_are_reported() {
    let source = r#"fn transfer(from: Id, to: Id, amount: Money) {}
fn compare(left: Id, right: Id) {}
fn mixed(name: Name, id: Id) {}
struct Range;
impl Range {
    fn new(start: u32, end: u32) -> Self { Self }
    fn shift(&self, start: u32, end: u32) { Self::new(end, start); } // BAD
    fn mirror(&self, start: u32, end: u32) { self.mirror(end, start); }
}
impl Range { fn reversed(&self) -> Self { Self::new(self.end, self.start) } }
fn matrix(m01: f32, m10: f32) {}
struct Other;
impl Other { fn new(end: u32, start: u32) -> Self { Self } }
fn run(from: Id, to: Id, order: Order) {
    transfer(from, to, amount);
    transfer(to, from, amount); // BAD
    transfer(order.to, &order.from, amount); // BAD
    transfer(to, other, amount);
    compare(right, left);
    mixed(id, name);
    Range::new(end, start); // BAD
    Other::new(end, start);
    range.shift(end, start); // BAD
    unknown(to, from);
    matrix(m10, m01);
    #[cfg(test)] transfer(to, from, amount);
}
"#;
    let found = lines(source, "--domain-design", "domain-swapped-arguments", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn state_table_rows_must_not_be_removed_or_replaced_without_guards() {
    for (statement, missing) in [
        ("DELETE FROM orders WHERE id = $1", "state, version"),
        ("DELETE FROM orders", "state, version"),
        (
            "delete from only public.orders o using jobs j where o.version = $1 and j.id = o.job",
            "state",
        ),
        (
            "WITH gone AS (DELETE FROM orders WHERE state = 'draft' RETURNING id) SELECT * FROM gone",
            "version",
        ),
        ("REPLACE INTO orders (id) VALUES (?)", "state, version"),
        (
            "INSERT OR REPLACE INTO orders (id) VALUES (?)",
            "state, version",
        ),
        ("TRUNCATE TABLE orders CASCADE", "state, version"),
        ("TRUNCATE jobs, orders", "state, version"),
    ] {
        let ds = report(persistence(ORDERS, &sql(statement), ""), 1);
        assert_eq!(ds.len(), 1, "{statement}: {ds:#?}");
        assert_eq!(ds[0]["rule"], "domain-unguarded-update");
        let message = ds[0]["message"].as_str().unwrap();
        assert!(message.ends_with(&format!(": {missing}")), "{message}");
    }
    let guarded = "DELETE FROM orders WHERE id = $1 AND state = 'draft' AND version = $2";
    let ds = report(persistence(ORDERS, &sql(guarded), &sql(guarded)), 1);
    assert_eq!(ds.len(), 1, "{ds:#?}");
    assert_eq!(ds[0]["rule"], "domain-persistence-bypass");
    for other in [
        "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders)",
        "DELETE FROM items USING orders WHERE items.order_id = orders.id",
        "REPLACE INTO stats (n) SELECT count(*) FROM orders",
        "SELECT replace(name, 'a', 'b') FROM orders",
        "CREATE TABLE items (id int REFERENCES orders ON DELETE CASCADE)",
        "Failed to delete from orders",
        "Delete from orders failed",
        "TRUNCATE jobs",
    ] {
        let ds = report(persistence(ORDERS, &sql(other), ""), 0);
        assert!(ds.is_empty(), "{other}: {ds:#?}");
    }
}

#[test]
fn a_guarded_update_needs_its_row_count_checked() {
    let source = r##"
async fn run(db: &Db) -> Result<(), E> {
    sqlx::query("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2").execute(db).await?; // BAD
    let _ = sqlx::query!("DELETE FROM orders WHERE state = $1 AND version = $2", s, v).execute(db).await; // BAD
    conn.execute("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2", []).map_err(E::Db)?; // BAD
    if let Err(e) = conn.execute("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2", []) { return Err(e); } // BAD
    let done = sqlx::query("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2").execute(db).await?;
    if done.rows_affected() == 0 { return Err(E::Conflict); }
    sqlx::query("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2 RETURNING id").fetch_one(db).await?;
    sqlx::query("UPDATE jobs SET a = 1 WHERE state = $1 AND version = $2").execute(db).await?;
    check(conn.execute("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2", [])?)?;
    transaction(|tx| { let n = tx.execute("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2", [])?; check(n) }).execute()?;
    conn.execute("UPDATE orders SET a = 1 WHERE state = $1 AND version = $2", []).map(|_| ()) // BAD
}
"##;
    let ds = report(persistence(ORDERS, source, ""), 0);
    let found: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unchecked-update", "{d:#?}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(source));
}

#[test]
fn partial_updates_are_followed_into_methods_on_self() {
    let source = r#"struct Order { items: Vec<Item> }
impl Order {
    fn bump(&mut self) { self.n += 1; }
    fn add(&mut self, x: Item) { self.items.push(x); }
    fn outer(&mut self) { self.bump(); }
    fn size(&mut self) -> usize { self.items.len() }
    fn direct(&mut self) -> Result<(), E> {
        self.bump(); // BAD
        charge()?;
        Ok(())
    }
    fn collection(&mut self, x: Item) -> Result<(), E> {
        self.add(x); // BAD
        charge()?;
        Ok(())
    }
    fn nested(&mut self) -> Result<(), E> {
        self.outer(); // BAD
        charge()?;
        Ok(())
    }
    fn reads(&mut self) -> Result<(), E> {
        self.size();
        self.unknown();
        charge()?;
        Ok(())
    }
    fn undone(&mut self, x: Item) -> Result<(), E> {
        self.add(x);
        if let Err(e) = charge() { self.outer(); return Err(e); }
        Ok(())
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn row_counts_are_followed_through_sql_in_variables_and_constants() {
    let update = "UPDATE orders SET a = 1 WHERE state = $1 AND version = $2";
    let source = r##"
async fn run(db: &Db) -> Result<(), E> {
    sqlx::query(PAY).execute(db).await?; // BAD
    sqlx::query(Self::HOLD).execute(db).await?; // BAD
    let sql = "$UPDATE";
    conn.execute(sql, [])?; // BAD
    let text: String = format!("$UPDATE");
    conn.execute(&text, [])?; // BAD
    let query = sqlx::query("$UPDATE");
    query.execute(db).await?; // BAD
    let n = conn.execute(sql, [])?;
    check(n)?;
    sqlx::query(PAY).fetch_one(db).await?;
    { let sql = "SELECT 1"; conn.execute(sql, [])?; }
    conn.execute(sql, [])?; // BAD
    let sql = "UPDATE jobs SET a = 1";
    conn.execute(sql, [])?;
    conn.execute(OTHER, [])?;
}
fn separate() { conn.execute(text, []); }
const PAY: &str = "$UPDATE";
const OTHER: &str = "SELECT 1";
impl Store { const HOLD: &'static str = "$UPDATE"; }
"##
    .replace("$UPDATE", update);
    let ds = report(persistence(ORDERS, &source, ""), 0);
    let found: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unchecked-update", "{d:#?}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(&source));
}

#[test]
fn merges_and_joined_deletes_of_state_tables_need_guards() {
    for (statement, missing) in [
        (
            "MERGE INTO orders o USING jobs j ON o.id = j.id WHEN MATCHED THEN UPDATE SET state = j.state",
            "state, version",
        ),
        (
            "MERGE INTO orders AS o USING jobs j ON o.id = j.id AND o.version = j.version WHEN MATCHED THEN DELETE",
            "state",
        ),
        (
            "MERGE orders USING jobs j ON orders.id = j.id WHEN NOT MATCHED THEN INSERT (id) VALUES (j.id) WHEN MATCHED AND orders.state = 'draft' THEN UPDATE SET a = 1",
            "version",
        ),
        (
            "MERGE INTO orders o USING jobs j ON o.state = j.state AND o.version = j.version WHEN NOT MATCHED BY SOURCE THEN DELETE",
            "state, version",
        ),
        (
            "DELETE o FROM orders o JOIN jobs j ON j.id = o.job WHERE o.version = ?",
            "state",
        ),
        (
            "DELETE i, orders FROM items i JOIN orders ON orders.id = i.order_id WHERE i.id = ?",
            "state, version",
        ),
    ] {
        let ds = report(persistence(ORDERS, &sql(statement), ""), 1);
        assert_eq!(ds.len(), 1, "{statement}: {ds:#?}");
        assert_eq!(ds[0]["rule"], "domain-unguarded-update");
        let message = ds[0]["message"].as_str().unwrap();
        assert!(
            message.ends_with(&format!(": {missing}")),
            "{statement}: {message}"
        );
    }
    for accepted in [
        "MERGE INTO orders o USING jobs j ON o.id = j.id AND o.version = j.version WHEN MATCHED AND o.state = 'draft' THEN UPDATE SET a = 1",
        "MERGE INTO orders o USING jobs j ON o.id = j.id WHEN NOT MATCHED THEN INSERT (id) VALUES (j.id)",
        "MERGE INTO orders o USING jobs j ON o.id = j.id WHEN MATCHED THEN DO NOTHING",
        "MERGE INTO items i USING orders o ON o.id = i.order_id WHEN MATCHED THEN UPDATE SET a = 1",
        "DELETE i FROM items i JOIN orders o ON o.id = i.order_id WHERE i.id = ?",
        "DELETE o FROM orders o WHERE o.state = ? AND o.version = ?",
        "Merge orders when matched",
        "Delete old rows from orders where possible",
    ] {
        let ds = report(persistence(ORDERS, &sql(accepted), ""), 0);
        assert!(ds.is_empty(), "{accepted}: {ds:#?}");
    }
}

#[test]
fn every_way_to_ignore_a_row_count_is_reported() {
    let update = "UPDATE orders SET a = 1 WHERE state = $1 AND version = $2";
    let source = r##"
fn run() -> Result<(), E> {
    sqlx::query(PAY).execute(db).await?; // BAD
    sqlx::query(sql::PAY).execute(db).await?; // BAD
    let _done = conn.execute("$UPDATE", [])?; // BAD
    drop(conn.execute("$UPDATE", [])?); // BAD
    sqlx::query("$UPDATE").execute(db).trace_query().await?; // BAD
    sqlx::query("$UPDATE").execute(db).await?.require_one()?;
    if conn.execute("$UPDATE", []).is_err() { return Err(E); } // BAD
    if let Ok(_) = conn.execute("$UPDATE", []) { log(); } // BAD
    match conn.execute("$UPDATE", []) { Ok(_) => {} Err(e) => return Err(e) } // BAD
    match conn.execute("$UPDATE", []) { Ok(0) => return Err(E), Ok(_) => {} Err(e) => return Err(e) }
    if let Ok(n) = conn.execute("$UPDATE", []) { check(n)?; }
    sqlx::query(AMBIGUOUS).execute(db).await?;
    sqlx::query(LOCAL).execute(db).await?;
    Ok(())
}
const LOCAL: &str = "SELECT 1";
mod a { const AMBIGUOUS: &str = "SELECT 1"; }
"##
    .replace("$UPDATE", update);
    let other = "const PAY: &str = \"$UPDATE\"; const LOCAL: &str = \"$UPDATE\"; const AMBIGUOUS: &str = \"$UPDATE\";"
        .replace("$UPDATE", update);
    let config = ORDERS.replace("src/store.rs", "src");
    let ds = report(persistence(&config, &source, &other), 0);
    let found: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unchecked-update", "{d:#?}");
            assert_eq!(d["file"], "./src/store.rs");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(&source));
}

#[test]
fn files_of_development_only_modules_are_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, source: &str| {
        let path = dir.path().join("src").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    };
    let impure = "fn f() { std::env::vars(); }";
    write(
        "lib.rs",
        "mod store; /** docs */ #[cfg(test)] mod tests; #[cfg(test)] #[path = \"other/fixture.rs\"] mod f; #[cfg(unix)] mod unix;",
    );
    write("tests.rs", "mod nested;");
    write("tests/nested.rs", impure);
    write("other/fixture.rs", impure);
    write(
        "store.rs",
        "#[cfg(test)] mod tests; mod inline { #[cfg(test)] mod tests; } #[cfg(test)] mod checks { mod deep; }",
    );
    write("store/tests/mod.rs", impure);
    write("store/inline/tests.rs", impure);
    write("store/checks/deep.rs", impure);
    write("store/rows.rs", impure);
    write("unix.rs", impure);
    write("notes.txt", "This is not Rust.");
    let ds = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain-design", "src"])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        1,
    );
    let files: Vec<_> = ds.iter().map(|d| d["file"].as_str().unwrap()).collect();
    assert_eq!(files, ["src/store/rows.rs", "src/unix.rs"]);
}

#[test]
fn declarations_in_modules_and_traits_are_known_to_other_items() {
    let source = r#"
mod bank {
    trait Ledger { fn transfer(from: u64, to: u64); }
    fn refund(from: u64, to: u64) {}
}
#[cfg(test)]
mod tests { fn audit(from: u64, to: u64) {} }
fn run(from: u64, to: u64) {
    Ledger::transfer(to, from); // BAD
    bank::refund(to, from); // BAD
    Ledger::transfer(from, to);
    audit(to, from);
}
"#;
    let found = lines(source, "--domain-design", "domain-swapped-arguments", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn writes_are_followed_through_several_methods_and_modules() {
    let source = r#"
pub struct Order { items: Vec<u32>, total: u32 }
impl Order {
    pub fn place(&mut self) -> Result<(), Error> {
        self.first(); // BAD
        check()?;
        Ok(())
    }
    fn first(&mut self) { self.second() }
    fn second(&mut self) { self.third() }
    pub fn read(&mut self) -> Result<(), Error> {
        self.look();
        check()?;
        Ok(())
    }
    fn look(&mut self) -> u32 { self.total }
}
mod stock {
    impl Order { pub fn third(&mut self) { self.items.push(1); } }
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn a_target_without_a_value_is_named_in_the_error() {
    for flag in [
        "--domain",
        "--domain-design",
        "--domain-persistence",
        "--domain-deps",
        "--domain-clippy",
        "--oracle",
        "--production",
    ] {
        let output = lint("", &[flag, ""]);
        assert_eq!(output.status.code(), Some(2));
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            error.contains(&format!("invalid lint option: {flag}")),
            "{error}"
        );
    }
    for model in ["#model", "oracle.rs#", "oracle.rs#a::"] {
        let output = lint("fn model() {}", &["--model", model]);
        assert_eq!(output.status.code(), Some(2));
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(error.contains("expected --model"), "{error}");
    }
}

#[test]
fn an_unreadable_configuration_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("tenkei.toml")).unwrap();
    fs::write(dir.path().join("oracle.rs"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["lint", "--oracle", "oracle.rs"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("tenkei.toml"));
}

#[test]
fn a_disabled_wildcard_rule_does_not_run_clippy() {
    let config = "[lint.rules]\ndomain-wildcard = 'off'\n";
    let output = lint_with(config, "", &["--domain-clippy", "missing/Cargo.toml"]);
    assert!(report(output, 0).is_empty());
}

#[test]
fn a_crate_that_does_not_compile_shows_the_compiler_error() {
    if !Command::new("cargo")
        .args(["clippy", "--version"])
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='broken'\nedition='2024'\n[lib]\npath='lib.rs'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "fn unused() {}\npub fn f() -> u32 { \"text\" }\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["lint", "--domain-clippy", "Cargo.toml"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("mismatched types"), "{error}");
}

#[test]
fn probes_are_checked_in_every_kind_of_body() {
    let source = r#"
use tenkei::probe::Probes;
struct Service;
impl Service {
    fn method(&self, probe: &mut Probes) { probe.record(name, true); } // BAD
}
fn run(probe: &mut Probes, parens: &mut (Probes), alias: <Other as tenkei::probe>::Probes) {
    if ready {
        probe.record(name, true); // BAD
    }
    while ready {
        probe.record(name, true); // BAD
    }
    for item in items {
        probe.record(name, true); // BAD
    }
    for probe in others { probe.record(name, true); }
    match item {
        Some(probe) => probe.record(name, true),
        None => probe.record(name, true), // BAD
    }
    let later = || probe.record(name, true); // BAD
    let other = |probe| probe.record(name, true);
    parens.record(name, true); // BAD
    alias.record(name, true);
    (probe).record(name, true); // BAD
    (&mut probe).record(name, true); // BAD
    (&mut *probe).record(name, true); // BAD
    (*probe).record(name, true); // BAD
    (!probe).record(name, true);
    let fresh = Probes::new();
    fresh.record(name, true); // BAD
    let built = Recorder::new();
    built.record(name, true);
    let qualified = <Other as tenkei::probe::Probes>::new();
    qualified.record(name, true);
    let typed: Probes = build();
    typed.record(name, true); // BAD
    let probe: Recorder = probe;
    probe.record(name, true);
}
"#;
    let found = lines(source, "--production", "probe-form", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn a_probe_needs_a_literal_name_and_a_condition_without_effects() {
    let record = [
        r#"probe.record("todo#present", true);"#,
        r#"probe.record("my-app2#Site.a-1", true);"#,
        r#"probe.record("todo#x", items.iter().any(|item| item.present));"#,
        r#"probe.record("todo#x", ready(&items));"#,
        r#"probe.record("todo#x"); // BAD"#,
        r#"Probes::record(probe, "todo#x"); // BAD"#,
        r#"probe.record("todo", true); // BAD"#,
        r##"probe.record("#site", true); // BAD"##,
        r#"probe.record("Todo#site", true); // BAD"#,
        r#"probe.record("2do#site", true); // BAD"#,
        r#"probe.record("to_do#site", true); // BAD"#,
        r#"probe.record("todo#", true); // BAD"#,
        r#"probe.record("todo#1st", true); // BAD"#,
        r#"probe.record("todo#a_b", true); // BAD"#,
        r#"probe.record("todo#x", { seen = true; seen }); // BAD"#,
        r#"probe.record("todo#x", load().await); // BAD"#,
        r#"probe.record("todo#x", unsafe { peek() }); // BAD"#,
        r#"probe.record("todo#x", check!(items)); // BAD"#,
        r#"probe.record("todo#x", advance(&mut items)); // BAD"#,
        r#"probe.record("todo#x", items.iter().any(|item| { item.present })); // BAD"#,
    ]
    .join("\n#[cfg(debug_assertions)] ");
    let source = format!(
        "use tenkei::probe::Probes;\nasync fn run(probe: &mut Probes) {{\n#[cfg(debug_assertions)] {record}\n}}\n"
    );
    let found = lines(&source, "--production", "probe-form", 1);
    assert_eq!(found, marked(&source));
}

#[test]
fn unqualified_property_macros_and_tool_attributes_are_recognized() {
    let source = r#"
proptest! {}
prop_state_machine! {}
other! {}
"#;
    let found = lines(source, "--oracle", "oracle-property-only", 1);
    assert_eq!(found, [2, 3]);

    let source = r#"
#[allow(tenkei::no_disabled)] // BAD
fn a() {}
#[allow(oracle::no_disabled)] // BAD
fn b() {}
#[allow(clippy::unwrap_used)]
fn c() {}
#[allow(tenkei)]
fn d() {}
"#;
    let found = lines(source, "--oracle", "no-oracle-disable", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn a_model_is_found_in_its_module_and_local_items_hide_imports() {
    let source = r#"
use std::{env::{self}, fs, time::SystemTime};
mod other { fn model() {} }
mod chosen { use std::env::{self}; fn model() { env::vars(); } }
fn shadowed() {
    struct SystemTime;
    SystemTime::now();
    {
        type SystemTime = Fixed;
        SystemTime::now();
    }
    mod env {}
    env::vars();
}
"#;
    let run = |model: &str, status| {
        report(
            lint(source, &["--model", &format!("oracle.rs#{model}")]),
            status,
        )
    };
    let found = run("chosen::model", 1);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["line"], 4);
    assert!(run("other::model", 0).is_empty());
    assert!(run("shadowed", 0).is_empty());

    for local in ["struct Clock;", "type Clock = Fixed;", "mod Clock {}"] {
        let source = format!(
            "use std::time::SystemTime as Clock;\nfn model() {{ {local} Clock::now(); }}\nfn read() {{ Clock::now(); }}"
        );
        assert!(report(lint(&source, &["--model", "oracle.rs#model"]), 0).is_empty());
        assert_eq!(
            report(lint(&source, &["--model", "oracle.rs#read"]), 1).len(),
            1
        );
    }
}

#[test]
fn effects_are_found_in_every_kind_of_body_except_development_statements() {
    let source = r#"
use chrono::Utc;
use std::env::vars;
fn run() {
    if ready { vars(); } // BAD
    while ready { vars(); } // BAD
    for item in items { vars(); } // BAD
    match item { Some(x) => { vars(); } None => {} } // BAD
    let later = |x| vars(); // BAD
    check!(vars()); // BAD
    check!(item.vars());
    check!(vars);
    apply!(Utc::now); // BAD
    check!(at: Utc::now()); // BAD
    check!(at: &Utc::now()); // BAD
    check!(x, &Utc::now()); // BAD
    #[cfg(test)]
    let started = vars();
    #[cfg(test)]
    started = vars();
    #[cfg(test)]
    vars;
    #[cfg(test)]
    table[vars()];
    #[cfg(test)]
    !vars();
    #[cfg(test)]
    (vars());
    #[cfg(test)]
    vars().next();
    #[cfg(test)]
    { vars(); }
    #[cfg(test)]
    if ready { vars(); }
    #[cfg(test)]
    match item { _ => vars() };
    #[cfg(test)]
    return vars();
}
"#;
    let found = lines(source, "--domain-design", "domain-impure", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn types_in_modules_are_checked_and_other_types_are_left_alone() {
    let source = r#"
mod inner {
    pub struct Id(pub u32); // BAD
}
struct Range { start: u32, end: u32 }
impl From<u32> for Range { fn from(x: u32) -> Self { Range { start: x, end: x } } }
struct Count(u32);
impl Count {
    pub fn limit() -> u32 { 3 }
    pub fn shared() -> Result<Self, Error> { check() }
}
"#;
    let found = lines(source, "--domain", "domain-private-field", 1);
    assert_eq!(found, marked(source));

    let source = r#"
struct Count(u32);
impl Count {
    pub fn zero() -> Self { Self(0) } // BAD
    pub fn one() -> Count { Self(1) } // BAD
}
"#;
    let found = lines(source, "--domain", "domain-constructor", 1);
    assert_eq!(found, marked(source));

    let source = r#"
struct Count(u32);
impl<'de> Deserialize<'de> for Count { // BAD
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        u32::deserialize(d).map(custom)
    }
}
"#;
    let found = lines(source, "--domain", "domain-impl", 1);
    assert_eq!(found, marked(source));

    let source = r#"
enum State {
    Ready(u32), // BAD
    #[cfg(test)]
    Fixture(bool),
}
"#;
    let ds = report(lint_with(OPT_IN, source, &["--domain", "oracle.rs"]), 0);
    let found: Vec<_> = ds.iter().map(|d| d["line"].as_u64().unwrap()).collect();
    assert_eq!(found, marked(source));
}

#[test]
fn a_dependency_is_reported_at_its_key() {
    let source = "[package]\nname='domain'\n[dependencies]\nfirst='1'\n  second='1'\n";
    let ds = report(lint(source, &["--domain-deps", "oracle.rs"]), 1);
    let at: Vec<_> = ds
        .iter()
        .map(|d| (d["line"].as_u64().unwrap(), d["column"].as_u64().unwrap()))
        .collect();
    assert_eq!(at, [(4, 1), (5, 3)]);
}

#[test]
fn only_types_that_erase_the_cause_are_erased_errors() {
    let source = r#"
pub fn borrowed() -> Result<(), &'static anyhow::Error> { todo!() } // BAD
pub fn shared() -> Result<(), std::sync::Arc<dyn std::error::Error>> { todo!() } // BAD
pub fn displayed() -> Result<(), Box<dyn std::fmt::Display>> { todo!() }
pub fn module() -> Result<(), store::Failure> { todo!() }
pub fn error() -> Result<(), store::Error> { todo!() }
pub fn report() -> Result<(), store::Report> { todo!() }
pub fn chain() -> Result<(), anyhow::Chain> { todo!() }
pub fn handler() -> Result<(), eyre::Handler> { todo!() }
pub fn collected() -> Result<(), Attempts<anyhow::Error>> { todo!() }
"#;
    let found = lines(source, "--domain-design", "domain-erased-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn development_only_declarations_have_no_design_warnings() {
    let source = r#"
#[cfg(test)] struct FixtureEvent { kind: String }
#[cfg(test)] enum Message { Start { command: String } }
#[cfg(test)] type Id = u64;
#[cfg(test)] trait Store { fn save(&self) -> Result<(), String>; }
type Orders = Vec<Order>;
"#;
    assert!(report(lint(source, &["--domain-design", "oracle.rs"]), 0).is_empty());
}

#[test]
fn only_a_public_method_that_assigns_through_self_is_a_setter() {
    let source = r#"impl Order {
    pub fn set_name(&mut self, name: Name) {} // BAD
    pub fn add(&mut self, item: Item) {}
    pub fn set_view(&self) -> View { todo!() }
    pub fn set_owner(mut self, owner: Owner) -> Self { self }
}
"#;
    let ds = report(
        lint_with(OPT_IN, source, &["--domain-design", "oracle.rs"]),
        0,
    );
    let found: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-public-setter");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(source));
}

#[test]
fn a_state_inspection_counts_only_where_it_controls_the_transition() {
    let source = r#"impl Order {
    pub fn borrowed(&mut self) {
        let now = &self.state;
        if *now != State::Draft { return; }
        self.state = State::Paid;
    }
    pub fn derived(&mut self) {
        let next = self.state.label();
        if next.is_empty() { return; }
        self.state = State::Paid; // BAD
    }
    pub fn other_name(&mut self) { self.owner = NOBODY; }
    pub fn nested(&mut self) {
        assert!(allowed(self.state));
        self.state = State::Paid;
    }
    pub fn called(&mut self) {
        assert!(self.can_pay());
        self.state = State::Paid;
    }
    pub fn local(&mut self) {
        let now = self.state;
        assert_eq!(now, State::Draft);
        self.state = State::Paid;
    }
    pub fn asserted_elsewhere(&mut self, other: &Order) {
        assert!(other.state == State::Draft);
        self.state = State::Paid; // BAD
    }
    pub fn inspected_elsewhere(&mut self, other: &mut Order) {
        if other.state == State::Draft { return; }
        other.state = State::Draft;
        self.state = State::Paid; // BAD
    }
    pub fn otherwise(&mut self) {
        if self.state == State::Draft { log(); } else { return; }
        self.state = State::Paid;
    }
    pub fn panics(&mut self) {
        if self.state != State::Draft { panic!("paid twice"); }
        self.state = State::Paid;
    }
    pub fn arm_panics(&mut self) {
        match self.state { State::Draft => {} _ => panic!("paid twice") }
        self.state = State::Paid;
    }
    pub fn arm_fails(&mut self) -> Result<(), E> {
        let ready = match self.state { State::Draft => Ok(()), _ => Err(E::Bad) };
        ready?;
        self.state = State::Paid;
        Ok(())
    }
    pub fn logs(&mut self) {
        if self.state == State::Draft { log!("draft"); }
        self.state = State::Paid; // BAD
    }
    pub fn prints(&mut self) {
        log!("{:?}", self.state);
        self.state = State::Paid; // BAD
    }
    pub fn ensured(&mut self) -> Result<(), E> {
        ensure!(self.state == State::Draft, E::Bad);
        self.state = State::Paid;
        Ok(())
    }
    pub fn in_arm(&mut self, kind: Kind) {
        match kind {
            Kind::Pay => self.state = State::Paid, // BAD
            Kind::Keep => {}
        }
    }
    pub fn in_loop(&mut self) {
        while self.state == State::Draft { self.state = State::Paid; }
        self.state = State::Paid; // BAD
    }
    pub fn in_other_loop(&mut self) {
        while waiting() {
            self.state = State::Paid; // BAD
        }
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-transition-bypass", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn a_named_validation_result_is_not_discarded() {
    let source = r#"impl Order {
    fn run(&mut self) -> bool {
        #[cfg(test)]
        let _ = self.validate();
        let _ = self.validate(); // BAD
        let valid = self.validate();
        valid.is_ok()
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-validation-discarded", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn cloned_arguments_keep_their_names() {
    let source = r#"fn transfer(from: Id, to: Id) -> Id { from }
fn run(from: Id, to: Id) {
    transfer(to.clone(), from.clone()); // BAD
    transfer(to.next(), from.next());
    transfer(to.clone(1), from.clone(1));
    let moved = transfer(to, from); // BAD
    #[cfg(test)]
    let moved = transfer(to, from);
}
"#;
    let found = lines(source, "--domain-design", "domain-swapped-arguments", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn unchecked_try_from_ignores_test_versions_and_other_types() {
    let source = r#"
struct Count(u32);
impl TryFrom<u32> for Count {
    type Error = Invalid;
    #[cfg(not(test))]
    fn try_from(x: u32) -> Result<Self, Invalid> { validate(x)?; Ok(Self(x)) }
    #[cfg(test)]
    fn try_from(x: u32) -> Result<Self, Invalid> { Ok(Self(x)) }
}
struct Name { value: String }
impl TryFrom<String> for Name {
    type Error = Invalid;
    fn try_from(value: String) -> Result<Self, Invalid> { Ok(Draft { value }) }
}
struct Label { value: String }
impl TryFrom<String> for Label {
    type Error = Invalid;
    fn try_from(value: String) -> Result<Self, Invalid> { Ok(Label { value }) } // BAD
}
"#;
    let found = lines(source, "--domain-design", "domain-unchecked-try-from", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn a_write_is_reported_for_every_way_to_write_and_fail() {
    let source = r#"
struct Order<'a> { items: Vec<Item>, lines: HashMap<Id, Line>, pending: Option<Id>, log: &'a mut Vec<Item> }
impl Order<'_> {
    fn indexed(&mut self, x: Item) -> Result<(), E> {
        self.items[0] = x; // BAD
        charge()?;
        Ok(())
    }
    fn replaced(&mut self, id: Id) -> Result<(), E> {
        self.pending.replace(id); // BAD
        charge()?;
        Ok(())
    }
    fn through_reference(&mut self, x: Item) -> Result<(), E> {
        self.log.push(x); // BAD
        charge()?;
        Ok(())
    }
    fn borrowed(&mut self) -> Result<(), E> {
        let total = &mut self.total;
        *total += 1; // BAD
        charge()?;
        Ok(())
    }
    fn bound(&mut self, id: Id) -> Result<(), E> {
        if let Some(line) = self.lines.get_mut(&id) {
            line.count -= 1; // BAD
            charge()?;
        }
        Ok(())
    }
    fn bound_after_test(&mut self, id: Id) -> Result<(), E> {
        if self.open && let Some(line) = self.lines.get_mut(&id) {
            line.count -= 1; // BAD
            charge()?;
        }
        Ok(())
    }
    fn condition(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        if self.check()? { log(); }
        Ok(())
    }
    fn arm(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        let x = match self.kind { Kind::A => 1, _ => bail!("kind") };
        Ok(())
    }
    fn successful(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        self.check().map(|x| { self.n -= 1; x })?;
        Ok(())
    }
    fn describes_failure(&mut self) -> Result<(), E> {
        if self.expired() {
            self.failed = true; // BAD
            return Err(self.describe()?);
        }
        Ok(())
    }
    fn next_while(&mut self) -> Result<(), E> {
        while self.more() {
            charge()?;
            self.n += 1; // BAD
        }
        Ok(())
    }
    fn next_loop(&mut self) -> Result<(), E> {
        loop {
            charge()?;
            self.n += 1; // BAD
        }
    }
    fn swapped(&mut self, mut items: Vec<Item>) -> Result<(), E> {
        std::mem::swap(&mut self.items, &mut items); // BAD
        charge()?;
        Ok(())
    }
    fn swapped_from_local(&mut self, mut items: Vec<Item>) -> Result<(), E> {
        mem::swap(&mut items, &mut self.items); // BAD
        charge()?;
        Ok(())
    }
    fn swapped_and_half_restored(&mut self) -> Result<(), E> {
        if self.open {
            log();
        } else {
            mem::swap(&mut self.first, &mut self.second); // BAD
        }
        if let Err(e) = charge() { self.first = old(); return Err(e); }
        Ok(())
    }
    fn in_parentheses(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        (self.check())
    }
    fn in_block(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        { self.check() }
    }
    fn in_unsafe_block(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        unsafe { self.check() }
    }
    fn to_function(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        save(self.n)
    }
    async fn awaited(&mut self) -> Result<(), E> {
        self.n += 1; // BAD
        self.check().await
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn code_that_leaves_self_unchanged_is_not_a_partial_update() {
    let source = r#"
struct Order { items: Vec<Item>, lines: HashMap<Id, Line>, seen: HashSet<Id> }
struct Line { items: Repo }
impl Order {
    #[cfg(test)]
    fn note(&mut self) { self.n += 1; }
    #[cfg(not(test))]
    fn note(&mut self) {}
    fn advanced(mut self) -> Self { self.n += 1; self }
    fn calls(&mut self) -> Result<(), E> {
        self.note();
        let next = self.advanced();
        charge()?;
        Ok(())
    }
    fn temporary(&mut self, id: Id) -> Result<(), E> {
        (!self.seen).insert(id);
        charge()?;
        Ok(())
    }
    fn elsewhere(&mut self, other: &mut Order) -> Result<(), E> {
        let total = &mut other.total;
        *total += 1;
        charge()?;
        Ok(())
    }
    fn repository(&mut self, id: Id, x: Item) -> Result<(), E> {
        let line = self.lines.get_mut(&id).ok_or(E::Missing)?;
        line.items.push(x);
        charge()?;
        Ok(())
    }
    fn rebinds(&mut self) -> Result<(), E> {
        let mut slot = &mut self.first;
        slot = &mut self.second;
        charge()?;
        Ok(())
    }
    async fn awaits(&mut self) -> Result<(), E> {
        self.n += 1;
        self.check().map_err(|e| { self.n -= 1; e }).await?;
        Ok(())
    }
    fn inspects_error(&mut self) -> Result<(), E> {
        self.n += 1;
        self.check().inspect_err(|e| self.n -= 1)?;
        Ok(())
    }
    fn handles_error(&mut self) -> Result<(), E> {
        self.n += 1;
        self.check().or_else(|e| { self.n -= 1; Err(e) })?;
        Ok(())
    }
    fn returns_handled_error(&mut self) -> Result<(), E> {
        self.n += 1;
        self.check().map_err(|e| { self.n -= 1; e })
    }
    fn tests_only(&mut self) -> Result<(), E> {
        self.n += 1;
        #[cfg(test)]
        let checked = self.check()?;
        #[cfg(test)]
        ensure!(self.n < 3);
        Ok(())
    }
    fn statement(&mut self) -> Result<(), E> {
        self.n += 1;
        if self.verbose { self.log() }
        Ok(())
    }
    fn compares(&mut self) -> Result<(), E> {
        let full = self.n == LIMIT;
        charge()?;
        Ok(())
    }
    fn measures(&mut self) -> Result<(), E> {
        let size = std::mem::size_of_val(&self.items);
        let first = io::take(&self.items);
        charge()?;
        Ok(())
    }
    fn swaps_locals(&mut self, mut a: Item, mut b: Item) -> Result<(), E> {
        std::mem::swap(&mut a, &mut b);
        charge()?;
        Ok(())
    }
    fn swaps_back(&mut self, mut items: Vec<Item>) -> Result<(), E> {
        std::mem::swap(&mut self.items, &mut items);
        if let Err(e) = charge() {
            std::mem::swap(&mut self.items, &mut items);
            return Err(e);
        }
        Ok(())
    }
    fn finishes(&mut self) -> Result<(), E> {
        self.n += 1;
        done()
    }
    fn always_returns(&mut self) -> Result<(), E> {
        self.n += 1;
        (if self.open { return Ok(()) } else { return done() })?;
        Ok(())
    }
    fn returns_early(&mut self) -> Result<(), E> {
        self.n += 1;
        keep(return Ok(()), loop { break 1; });
        charge()?;
        Ok(())
    }
    fn leaves_loop(&mut self) -> Result<(), E> {
        self.n += 1;
        loop {
            break;
            charge()?;
        }
        Ok(())
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_field_type_is_known_only_when_its_declarations_agree() {
    let source = r#"
mod a { struct Order { items: Vec<Item>, parts: Vec<Item> } }
mod b { struct Order { items: Vec<Item>, parts: Repo } }
impl Order {
    fn agreed(&mut self, x: Item) -> Result<(), E> {
        self.items.push(x); // BAD
        charge()?;
        Ok(())
    }
    fn ambiguous(&mut self, x: Item) -> Result<(), E> {
        self.parts.push(x);
        charge()?;
        Ok(())
    }
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn a_constant_shared_by_files_is_followed_only_when_they_agree() {
    let update = "UPDATE orders SET a = 1 WHERE state = $1 AND version = $2";
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| fs::write(dir.path().join(path), text).unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    write("tenkei.toml", &ORDERS.replace("src/store.rs", "src"));
    let constants =
        |mixed: &str| format!("const SAME: &str = \"{update}\"; const MIXED: &str = \"{mixed}\";");
    write("src/a.rs", &constants(update));
    write("src/b.rs", &constants("SELECT 1"));
    write(
        "src/store.rs",
        "fn run() {\n    conn.execute(SAME, []);\n    conn.execute(MIXED, []);\n}\n",
    );
    let ds = report(
        Command::new(env!("CARGO_BIN_EXE_tenkei"))
            .args(["lint", "--domain-persistence", "src"])
            .current_dir(dir.path())
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(ds.len(), 1, "{ds:#?}");
    assert_eq!(ds[0]["file"], "src/store.rs");
    assert_eq!(ds[0]["line"], 2);
}

#[test]
fn row_counts_are_followed_through_statics_and_typed_patterns() {
    let source = r##"
static PAY: &str = "$UPDATE";
fn run() -> Result<(), E> {
    conn.execute(PAY, [])?; // BAD
    let _: usize = conn.execute("$UPDATE", [])?; // BAD
    conn.execute("$UPDATE", []).map(|n| check(n))?;
    conn.execute("$UPDATE", []).and_then(|n| check(n))?;
    conn.execute("$UPDATE", []).and_then(|_| next())?; // BAD
    conn.execute("$UPDATE", []).map(|_done| ())?; // BAD
    let next = conn.execute("$UPDATE", []).and_then(|_| next())?; // BAD
    let n = conn
        .execute("$UPDATE", []) // BAD
        .and_then(|_| conn.execute("$UPDATE", []))?;
    check(n)?;
    conn.execute("SELECT 1", [])
        .and_then(|_| conn.execute("$UPDATE", []))?; // BAD
    conn.execute("$UPDATE", []) // BAD
        .and_then(|_| check(conn.execute("$UPDATE", [])?))?;
    Ok(())
}
"##
    .replace(
        "$UPDATE",
        "UPDATE orders SET a = 1 WHERE state = $1 AND version = $2",
    );
    let ds = report(persistence(ORDERS, &source, ""), 0);
    let found: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unchecked-update", "{d:#?}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(&source));
}

#[test]
fn only_the_pieces_of_one_sql_string_are_joined_in_a_macro() {
    let source = r##"
#[inline]
fn run() {
    log!("UPDATE orders SET a = 1 ", "WHERE state = $1 AND version = $2"); // BAD
    log!("UPDATE orders SET a = 1 " "WHERE state = $1 AND version = $2"); // BAD
    log!(other!("UPDATE orders SET a = 1 ", "WHERE state = $1 AND version = $2")); // BAD
    log!(vec!["UPDATE orders SET a = 1"]); // BAD
    log!(concat!("UPDATE orders SET a = 1 ", "WHERE state = $1 AND version = $2"));
    items! { #[doc = "UPDATE orders SET a = 1"] struct Documented; }
}
"##;
    let ds = report(persistence(ORDERS, source, ""), 1);
    let found: Vec<_> = ds
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unguarded-update", "{d:#?}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(source));
}

#[test]
fn unusual_sql_is_read_without_losing_a_condition() {
    for (statement, missing) in [
        ("{ UPDATE orders SET a = 1", "state, version"),
        (") UPDATE orders SET a = 1", "state, version"),
        ("UPDATE orders SET ?", "state, version"),
        (
            "WITH known AS (SELECT state FROM orders) UPDATE orders SET a = 1 WHERE state IN known AND version = $1",
            "state",
        ),
        (
            "UPDATE orders SET a = 1 WHERE state = $1 AND id IN (",
            "version",
        ),
        (
            "UPDATE orders o SET a = 1 FROM jobs j JOIN orders c ON c.id = j.id WHERE o.state = c.state AND o.version = $1",
            "state",
        ),
        (
            "UPDATE orders o SET a = 1 FROM jobs j, orders c WHERE o.state = c.state AND o.version = $1",
            "state",
        ),
        (
            "WITH c AS (SELECT state AS known FROM orders) UPDATE orders SET a = 1 FROM c WHERE state = known AND version = $1",
            "state",
        ),
        (
            "UPDATE orders SET a = 1 WHERE state = $1 AND version IS NOT DISTINCT FROM version",
            "version",
        ),
        (
            "UPDATE orders SET a = 1 WHERE state = (SELECT expected FROM plans WHERE id = $1) AND version = $2",
            "state",
        ),
    ] {
        let ds = report(persistence(ORDERS, &sql(statement), ""), 1);
        assert_eq!(ds.len(), 1, "{statement}: {ds:#?}");
        assert_eq!(ds[0]["rule"], "domain-unguarded-update");
        let message = ds[0]["message"].as_str().unwrap();
        assert!(
            message.ends_with(&format!(": {missing}")),
            "{statement}: {message}"
        );
    }
    for accepted in [
        "DELETE FROM orders o USING jobs j WHERE o.state = j.state AND o.version = j.version",
        "UPDATE orders SET a = 1 WHERE state = {state} AND version = {version}",
        "MERGE INTO orders o USING jobs j ON o.state = j.state AND o.version = j.version WHEN MATCHED THEN DELETE",
        "Do not truncate orders",
        "Then merge orders using jobs on id when matched then delete",
        "You must replace orders manually",
    ] {
        let ds = report(persistence(ORDERS, &sql(accepted), ""), 0);
        assert!(ds.is_empty(), "{accepted}: {ds:#?}");
    }
    // The exponent of a number and the name of a parameter are not columns.
    let config = ORDERS.replace(r#"["state", "version"]"#, r#"["e3", "n"]"#);
    let update = sql("UPDATE orders SET a = 1 WHERE e3 = 1e3 AND n = :n");
    assert!(report(persistence(&config, &update, ""), 0).is_empty());

    let config = format!("{ORDERS}conflict-key = 'any'\n");
    let update = sql(
        "INSERT INTO orders VALUES (?) ON CONFLICT DO UPDATE SET a = 1 WHERE state = $1 AND version = $2",
    );
    let ds = report(persistence(&config, &update, ""), 1);
    assert_eq!(ds.len(), 1, "{ds:#?}");
    assert_eq!(ds[0]["rule"], "domain-conflict-key");
}

#[test]
fn an_object_thrown_away_with_its_error_cannot_stay_half_updated() {
    let source = r#"
struct Total { sum: u64, rows: Vec<Row>, names: BTreeMap<Id, Name> }
impl Total {
    fn read(rows: &[Row]) -> Result<Self, E> {
        let mut total = Self { sum: 0, rows: vec![], names: BTreeMap::new() };
        total.add_all(rows)?;
        Ok(total)
    }
    fn add_all(&mut self, rows: &[Row]) -> Result<(), E> {
        for row in rows {
            self.rows.push(row.clone());
            self.add(row)?;
        }
        self.add_last()
    }
    pub(crate) fn add(&mut self, row: &Row) -> Result<(), E> {
        self.sum += row.amount;
        if self.sum > LIMIT { return Err(E::Limit); }
        Ok(())
    }
    fn add_last(&mut self) -> Result<(), E> {
        self.sum += 1;
        check()?;
        Ok(())
    }
    async fn load(&mut self) -> Result<(), E> {
        self.sum += 1;
        fetch().await?;
        Ok(())
    }
    fn skip(&mut self) -> Result<(), E> {
        self.sum += 1;
        check()?;
        Ok(())
    }
    fn finish(&mut self) -> Result<(), E> {
        self.sum += 1;
        check()?;
        Ok(())
    }
    fn into_report(mut self) -> Result<Report, E> {
        self.finish()?;
        Ok(Report(self.sum))
    }
}
async fn total() -> Result<Total, E> {
    let mut total = Total::default();
    total.load().await.map_err(E::Load)?;
    let mut other = Total::new(1).await?;
    return other.skip();
}
fn unrelated() {
    let done = report::finish();
    log!("{}", query.finish(1, 2));
    let finish = 1;
    keep(finish);
}
#[cfg(test)]
fn fixture(total: &mut Total) { total.skip().unwrap(); }
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn an_object_that_can_outlive_its_error_must_not_stay_half_updated() {
    // Each caller could still use the object, or cannot be checked.
    for caller in [
        "",
        "fn run(order: &mut Order) -> Result<(), E> { order.pay(1)?; Ok(()) }",
        "fn run(id: Id) -> Result<(), E> { let mut order = find(id)?; order.pay(1)?; Ok(()) }",
        "fn run(id: Id) -> Result<(), E> { let mut order = Order::find(id)?; order.pay(1)?; Ok(()) }",
        "fn run() { let mut order = Order { n: 0 }; if order.pay(1).is_err() { keep(order); } }",
        "fn run() { let mut order = Order { n: 0 }; let paid = order.pay(1); keep(order); }",
        "fn run() -> Result<(), E> { let mut order = Order { n: 0 }; let order = &mut stored; order.pay(1)?; Ok(()) }",
        "fn run() -> Result<(), E> { let mut order = Order { n: 0 }; for order in stored { order.pay(1)?; } Ok(()) }",
        "fn run() -> Result<(), E> { let mut order = Order { n: 0 }; order = find()?; order.pay(1)?; Ok(()) }",
        "fn run() -> Result<(), E> { { let mut order = Order { n: 0 }; } order.pay(1)?; Ok(()) }",
        "fn run() { let mut order = Order { n: 0 }; let paid = (|| { order.pay(1)?; Ok(()) })(); keep(order); }",
        "async fn run() { let mut order = Order { n: 0 }; let paid = async { order.pay(1)?; Ok(()) }.await; keep(order); }",
        "fn run() { let mut order = Order { n: 0 }; let paid = try { order.pay(1)?; }; keep(order); }",
        "fn run() { let mut order = Order { n: 0 }; assert!(order.pay(1).is_err()); keep(order); }",
        "fn run() { let mut order = Order { n: 0 }; log!(\"{}\", [order.pay(1)]); keep(order); }",
        "fn run() { let mut order = Order { n: 0 }; let paid = Order::pay(&mut order, 1); keep(order); }",
        "fn run() { let mut order = Order { n: 0 }; log!(Order::pay(&mut order, 1)); keep(order); }",
        "fn run() { let mut order = Order { n: 0 }; log!(order.pay(n: 1)); keep(order); }",
        "fn run() -> Result<(), E> { let mut order = Order { n: 0 }; order.pay(1).or_else(|e| retry(e))?; Ok(()) }",
        "impl Order { pub fn retry(&mut self) -> Result<(), E> { self.pay(1)?; Ok(()) } }",
        "impl Order { fn merge(&mut self, other: &mut Order) -> Result<(), E> { other.pay(1)?; Ok(()) } }
fn run(other: &mut Order) -> Result<(), E> { let mut order = Order { n: 0 }; order.merge(other)?; Ok(()) }",
        "impl Order { fn unused(&mut self) -> Result<(), E> { self.pay(1)?; Ok(()) } }",
        "impl Payable for Order { fn retry(&mut self) -> Result<(), E> { self.pay(1)?; Ok(()) } }",
        "trait Payable { fn retry(&mut self) -> Result<(), E> { self.pay(1)?; Ok(()) } }",
    ] {
        for built in [
            "",
            "fn new() -> Result<Order, E> { let mut order = Order { n: 0 }; order.pay(1)?; Ok(order) }",
        ] {
            // One harmless call does not excuse the others.
            let harmless = caller.is_empty() && !built.is_empty();
            let source = format!(
                "struct Order {{ n: u32 }}
impl Order {{
    fn pay(&mut self, n: u32) -> Result<(), E> {{
        self.n += n;
        check()?;
        Ok(())
    }}
}}
{built}
{caller}"
            );
            let found = lines(
                &source,
                "--domain-design",
                "domain-mutation-before-error",
                0,
            );
            assert_eq!(found, if harmless { vec![] } else { vec![4] }, "{source}");
        }
    }
}

#[test]
fn only_a_private_method_of_an_object_that_owns_its_data_is_excused() {
    for (declaration, implementation, reported) in [
        ("struct Order { n: u32 }", "impl Order { fn", false),
        (
            "struct Order<'a> { log: &'a Log }",
            "impl Order<'_> { fn",
            false,
        ),
        (
            "struct Order { next: Option<Box<Order>> }",
            "impl Order { fn",
            false,
        ),
        ("struct Order { n: u32 }", "impl Order { pub fn", true),
        (
            "struct Order { n: u32 }",
            "impl Payable for Order { fn",
            true,
        ),
        (
            "struct Order<'a> { log: &'a mut Log }",
            "impl Order<'_> { fn",
            true,
        ),
        (
            "struct Order<'a> { log: Vec<&'a mut Log> }",
            "impl Order<'_> { fn",
            true,
        ),
        (
            "struct Order<'a> { inner: Option<Inner<'a>> } struct Inner<'a> { log: &'a mut Log }",
            "impl Order<'_> { fn",
            true,
        ),
        (
            "struct Order<'a> { app: &'a App, rows: Rows<u32> } struct App { log: &'static mut Log } struct Rows<T> { all: Vec<T> }",
            "impl Order<'_> { fn",
            false,
        ),
        (
            "struct Order<'a> { rows: Rows<&'a mut Log> } struct Rows<T> { all: Vec<T> }",
            "impl Order<'_> { fn",
            true,
        ),
        ("struct Order<T> { log: T }", "impl<T> Order<T> { fn", true),
        ("use other::Order;", "impl Order { fn", true),
    ] {
        let source = format!(
            "{declaration}
{implementation} pay(&mut self) -> Result<(), E> {{
        self.n += 1;
        check()?;
        Ok(())
    }}
}}
fn run() -> Result<Order, E> {{ let mut order = Order::new(); order.pay()?; Ok(order) }}
"
        );
        let found = lines(
            &source,
            "--domain-design",
            "domain-mutation-before-error",
            0,
        );
        assert_eq!(found, if reported { vec![3] } else { vec![] }, "{source}");
    }
}

#[test]
fn a_public_method_of_another_type_with_the_same_name_is_reported() {
    let source = r#"
mod a {
    struct Order { n: u32 }
    impl Order { fn pay(&mut self) -> Result<(), E> { self.n += 1; check()?; Ok(()) } }
    fn run(pay: u32) -> Result<(), E> { let mut order = Order::new(pay); order.pay()?; Ok(()) }
}
mod b {
    struct Order { n: u32 }
    impl Order { pub fn pay(&mut self) -> Result<(), E> { self.n += 1; check()?; Ok(()) } } // BAD
}
"#;
    let found = lines(source, "--domain-design", "domain-mutation-before-error", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn callers_in_other_files_decide_whether_an_object_is_thrown_away() {
    let dir = tempfile::tempdir().unwrap();
    let run = |caller: &str| {
        fs::write(
            dir.path().join("a.rs"),
            "struct Order { n: u32 }
impl Order {
    pub(super) fn pay(&mut self) -> Result<(), E> {
        self.n += 1;
        check()?;
        Ok(())
    }
}
",
        )
        .unwrap();
        fs::write(dir.path().join("b.rs"), caller).unwrap();
        report(
            Command::new(env!("CARGO_BIN_EXE_tenkei"))
                .args(["lint", "--domain-design", "."])
                .current_dir(dir.path())
                .output()
                .unwrap(),
            0,
        )
        .len()
    };
    let built =
        "fn run() -> Result<(), E> { let mut order = Order::default(); order.pay()?; Ok(()) }";
    assert_eq!(run(built), 0);
    assert_eq!(run(&built.replace("Order::default()", "load()?")), 1);
}

#[test]
fn writes_through_lookups_locks_and_patterns_can_remain_after_an_error() {
    let source = r#"
struct Lines { rows: Vec<Item> }
impl Lines {
    fn add(&mut self, x: Item) { self.rows.push(x); }
    fn size(&self) -> usize { self.rows.len() }
}
struct Ledger { n: u32, items: Vec<Item> }
struct Pair(u32, Vec<Item>);
struct Order { n: u32, count: Cell<u32>, stock: HashMap<Id, u32>, items: Vec<Item>, lines: Lines, pair: Pair, ledger: Mutex<Ledger>, shared: Arc<RwLock<Ledger>>, cell: RefCell<Ledger> }
impl Order {
    fn entry(&mut self) -> Result<(), E> {
        *self.stock.entry(id).or_insert(0) += 1; // BAD
        check()?; Ok(())
    }
    fn inserted(&mut self) -> Result<(), E> {
        self.stock.entry(id).or_insert(1); // BAD
        check()?; Ok(())
    }
    fn inserted_lazily(&mut self) -> Result<(), E> {
        self.stock.entry(id).or_insert_with(one); // BAD
        check()?; Ok(())
    }
    fn modified(&mut self) -> Result<(), E> {
        self.stock.entry(id).and_modify(|n| *n += 1); // BAD
        check()?; Ok(())
    }
    fn bound_entry(&mut self) -> Result<(), E> {
        let slot = self.stock.entry(id).or_insert(0);
        let more = check()?;
        *slot += more;
        Ok(())
    }
    fn looked_up(&mut self) -> Result<(), E> {
        self.items.get_mut(0).ok_or(E)?.n -= 1; // BAD
        check()?; Ok(())
    }
    fn lookup_fails_first(&mut self) -> Result<(), E> {
        self.items.get_mut(0).ok_or(E)?.n -= 1;
        Ok(())
    }
    fn each(&mut self) -> Result<(), E> {
        self.items.iter_mut().for_each(|x| x.n = 0); // BAD
        check()?; Ok(())
    }
    fn each_pair(&mut self) -> Result<(), E> {
        self.stock.iter_mut().for_each(|(_, n)| *n = 0); // BAD
        check()?; Ok(())
    }
    fn each_read(&mut self) -> Result<(), E> {
        self.items.iter_mut().for_each(|x| { let mut n = x.n; n += 1; see(n); });
        self.items.iter().for_each(|x| see(x));
        check()?; Ok(())
    }
    fn slices(&mut self, more: &[Item]) -> Result<(), E> {
        self.items.extend_from_slice(more); // BAD
        check()?; Ok(())
    }
    fn set_cell(&self) -> Result<(), E> {
        self.count.set(1); // BAD
        check()?; Ok(())
    }
    fn local_collection(&mut self, x: Item) -> Result<(), E> {
        let items = &mut self.items;
        items.push(x); // BAD
        check()?; Ok(())
    }
    fn moved_borrow(&mut self) -> Result<(), E> {
        let found = self.items.get_mut(0);
        let item = found.ok_or(E)?;
        item.n += 1; // BAD
        check()?; Ok(())
    }
    fn part(&mut self, x: Item) -> Result<(), E> {
        self.lines.add(x); // BAD
        check()?; Ok(())
    }
    fn part_read(&mut self) -> Result<(), E> {
        self.lines.size();
        check()?; Ok(())
    }
    fn qualified(&mut self) -> Result<(), E> {
        Self::bump(self); // BAD
        check()?; Ok(())
    }
    fn qualified_by_name(&mut self) -> Result<(), E> {
        Order::bump(self); // BAD
        check()?; Ok(())
    }
    fn qualified_read(&mut self) -> Result<(), E> {
        Self::look(self);
        Other::bump(self);
        Self::bump(other);
        check()?; Ok(())
    }
    fn bump(&mut self) { self.n += 1; }
    fn look(&self) -> u32 { self.n }
    fn destructured(&mut self, x: Item) -> Result<(), E> {
        let Self { items: rows, .. } = self;
        rows.push(x); // BAD
        check()?; Ok(())
    }
    fn destructured_tuple(&mut self, x: Item) -> Result<(), E> {
        let Pair { 1: rows, .. } = &mut self.pair;
        rows.push(x); // BAD
        check()?; Ok(())
    }
    fn by_ref(&mut self) -> Result<(), E> {
        let Order { ref mut n, .. } = *self;
        *n += 1; // BAD
        check()?; Ok(())
    }
    fn copied(&mut self) -> Result<(), E> {
        let Self { mut n, .. } = *self;
        n += 1;
        let mut total = self.n;
        total += n;
        check()?; Ok(())
    }
    fn copied_parts(&mut self) -> Result<(), E> {
        let Self { mut pair, .. } = *self;
        pair.0 += 1;
        let mut item = self.items[0];
        item.n += 1;
        check()?; Ok(())
    }
    fn typed(&mut self, x: Item) -> Result<(), E> {
        let items: &mut Vec<Item> = &mut self.items;
        items.push(x); // BAD
        check()?; Ok(())
    }
    fn shadowed(&mut self, x: Item) -> Result<(), E> {
        let items = &mut self.items;
        let mut items = Vec::new();
        items.push(x);
        check()?; Ok(())
    }
    fn locked(&self, x: Item) -> Result<(), E> {
        let mut ledger = self.ledger.lock().unwrap_or_else(PoisonError::into_inner);
        ledger.items.push(x); // BAD
        check()?; Ok(())
    }
    async fn locked_async(&self) -> Result<(), E> {
        let mut ledger = self.shared.write().await;
        ledger.n += 1; // BAD
        check().await?; Ok(())
    }
    fn ref_cell(&self) -> Result<(), E> {
        self.cell.borrow_mut().n += 1; // BAD
        check()?; Ok(())
    }
    fn checked_under_lock(&self) -> Result<(), E> {
        let mut ledger = self.ledger.lock().map_err(|_| E)?;
        check()?;
        ledger.n += 1;
        Ok(())
    }
    fn works_on_a_copy(&self) -> Result<(), E> {
        let mut ledger = self.ledger.lock().unwrap().clone();
        ledger.n += 1;
        check()?; Ok(())
    }
    fn restores_under_lock(&self) -> Result<(), E> {
        let mut ledger = self.ledger.lock().unwrap();
        ledger.n += 1;
        check().map_err(|e| { ledger.n -= 1; e })?;
        Ok(())
    }
    fn restores_the_field(&mut self) -> Result<(), E> {
        let items = &mut self.items;
        items.push(x);
        if check().is_err() { self.items.pop(); return Err(E); }
        Ok(())
    }
    fn writes_to_a_port(&mut self, bytes: &[u8]) -> Result<(), E> {
        let mut sent = self.socket.write(bytes);
        sent.n += 1;
        check()?; Ok(())
    }
    fn next(&mut self) -> Option<Item> { None }
    fn owns_the_next_item(&mut self) -> Result<(), E> {
        let mut item = self.next().unwrap();
        item.n += 1;
        check()?; Ok(())
    }
}
enum Job { Open { n: u32 }, Retry(u32), Held([u32; 1]), Done }
impl Job {
    fn step(&mut self) -> Result<(), E> {
        match self {
            Self::Open { n } => { *n += 1; check()?; } // BAD
            Self::Retry(n) | Self::Held([n]) => see(n),
            Self::Done => {}
        }
        Ok(())
    }
    fn retry(&mut self) -> Result<(), E> {
        if let (Self::Retry(n)) = self {
            *n += 1; // BAD
            check()?;
        }
        Ok(())
    }
    fn held(&mut self) -> Result<(), E> {
        if let Self::Held([n]) = self {
            *n += 1; // BAD
            check()?;
        }
        Ok(())
    }
    fn either(&mut self) -> Result<(), E> {
        if let Self::Done | Self::Retry(n) = self {
            *n += 1; // BAD
            check()?;
        }
        Ok(())
    }
}
struct Cell { n: u32 }
impl Cell {
    fn set(&self, n: u32) { see(n); }
    fn run(&self) -> Result<(), E> {
        self.set(1);
        check()?; Ok(())
    }
}
"#;
    assert_eq!(
        lines(source, "--domain-design", "domain-mutation-before-error", 0),
        marked(source)
    );
}

#[test]
fn an_object_shared_behind_a_lock_outlives_its_error() {
    let source = |field: &str| {
        format!(
            r"
struct Order<'a> {{ inner: {field}, m: Marker<'a> }}
impl Order<'_> {{
    fn pay(&self) -> Result<(), E> {{
        self.inner.lock().unwrap().n += 1;
        check()?; Ok(())
    }}
}}
struct Shared {{ data: Mutex<Inner> }}
fn run() -> Result<(), E> {{ let order = Order::new(); order.pay()?; Ok(()) }}
"
        )
    };
    for (field, expected) in [
        ("Mutex<Inner>", &[][..]),
        ("Arc<str>", &[]),
        ("&'a str", &[]),
        ("Arc<Mutex<Inner>>", &[5]),
        ("Arc<Shared>", &[5]),
        ("Rc<RefCell<Inner>>", &[5]),
        ("&'a Mutex<Inner>", &[5]),
        ("&'a RwLock<Inner>", &[5]),
        ("&'a RefCell<Inner>", &[5]),
    ] {
        assert_eq!(
            lines(
                &source(field),
                "--domain-design",
                "domain-mutation-before-error",
                0
            ),
            expected,
            "{field}"
        );
    }
}

#[test]
fn a_transition_to_a_variant_with_data_needs_an_inspection() {
    let source = r"
enum State { New, Paid(u32) }
struct Order { state: State, order_state: State, exit_status: u32 }
impl Order {
    pub fn pay(&mut self, at: u32) { self.state = State::Paid(at); } // BAD
    pub fn named(&mut self) { self.order_state = State::New; } // BAD
    pub fn number(&mut self, n: u32) { self.exit_status = n; }
    pub fn next(&mut self) { self.state = next(self.state); }
    pub fn computed(&mut self) { self.state = State::next(1); }
    pub fn keeps(&mut self) { self.state = State::Paid(self.state.at()); }
    pub fn keeps_copy(&mut self) { let old = self.state; self.state = State::Paid(old.at()); }
    pub fn checked(&mut self, at: u32) { if self.open() { self.state = State::Paid(at); } }
    pub fn asserted(&mut self, at: u32) { debug_assert!(self.state == State::New); self.state = State::Paid(at); }
}
";
    assert_eq!(
        lines(source, "--domain-design", "domain-transition-bypass", 0),
        marked(source)
    );
}

#[test]
fn a_verdict_that_nobody_reads_is_discarded() {
    let source = r"
struct Order;
impl Order {
    async fn submit(&self) {
        let _ = self.validate().await; // BAD
        let _ignored = self.validate(); // BAD
        let _: Result<(), E> = self.validate(); // BAD
        drop(self.validate()); // BAD
        self.is_valid(); // BAD
        let _ = self.check_stock(1); // BAD
        verify(key); // BAD
        let named = self.validate();
        drop(named);
        if self.is_valid() {}
        self.check_in();
        let _permit = self.check_out();
        let _ = self.check_stock(1, 2);
        let _ = self.checked();
        let _ = other.verify_signature();
        self.ensure_room();
    }
    fn check_stock(&self, n: u32) -> Result<(), E> { Ok(()) }
    fn check_in(&self) {}
    fn check_out(&self) -> Result<Permit, E> { take() }
    fn checked(&self) -> Result<(), E> { Ok(()) }
    fn ensure_room(&self) -> bool { true }
}
impl Shelf { fn ensure_room(&self) -> &Room { &self.room } }
fn verify(key: Key) -> bool { true }
";
    assert_eq!(
        lines(source, "--domain-design", "domain-validation-discarded", 0),
        marked(source)
    );
}

#[test]
fn swapped_fields_getters_and_conversions_are_reported() {
    let source = r"
struct Range { from: u32, to: u32, size: u64, x: u32, y: u32 }
fn between(from: u32, to: u32) {}
fn build(from: u32, to: u32, size: u64, x: u32, y: u32, r: Range) {
    let a = Range { from: to, to: from }; // BAD
    let a = Range { from, to };
    let a = Range { from: size, size: from };
    let a = Range { x: y, y: x };
    let a = Range { from: r.to, to: r.from };
    let a = Unknown { from: to, to: from };
    between(r.to(), r.from()); // BAD
    between(to.as_str(), from.to_string()); // BAD
    between(*to, from? as u32); // BAD
    between(r.to(1), r.from(1));
    between(-r.to, -r.from);
    between(r.from(), r.to());
}
impl Range {
    fn new(from: u32, to: u32) -> Self { Self { from: to, to: from } } // BAD
    fn reply(from: u32, to: u32) -> Self { Self { from: to, to: from } }
}
";
    assert_eq!(
        lines(source, "--domain-design", "domain-swapped-arguments", 0),
        marked(source)
    );
}

#[test]
fn effects_are_found_through_glob_imports_and_elapsed() {
    let source = r"
use chrono::prelude::*;
use rand::prelude::*;
use std::{io, process};
fn run(started: Started, elapsed: Read) {
    Utc::now(); // BAD
    thread_rng(); // BAD
    StdRng::from_os_rng(); // BAD
    started.elapsed(); // BAD
    io::stdin(); // BAD
    io::stdout(); // BAD
    process::exit(1); // BAD
    process::abort();
    random();
    started.elapsed(now);
    Local::later();
}
mod own {
    use chrono::prelude::*;
    struct Utc;
    fn run() { Utc::now(); }
}
";
    assert_eq!(
        lines(source, "--domain-design", "domain-impure", 1),
        marked(source)
    );
    let own = "struct Timer; impl Timer { fn elapsed(&self) -> u32 { 1 } }\nfn run(t: Timer) { t.elapsed(); }";
    for target in ["--domain-design", "--model"] {
        let file = if target == "--model" {
            "oracle.rs#run"
        } else {
            "oracle.rs"
        };
        assert!(report(lint(own, &[target, file]), 0).is_empty());
    }
    assert!(
        report(
            lint(
                "impl Timer { fn run(&self) { self.elapsed(); } }",
                &["--domain-design", "oracle.rs"]
            ),
            0
        )
        .is_empty()
    );
    let model = report(
        lint(
            "fn run(t: Instant) { t.elapsed(); }",
            &["--model", "oracle.rs#run"],
        ),
        1,
    );
    assert_eq!(model[0]["rule"], "pure-model");
}

#[test]
fn row_counts_are_lost_in_batches_and_queries() {
    let sql = "UPDATE orders SET state = 'paid' WHERE id = 1 AND state = 'draft' AND version = 2";
    for (code, expected) in [
        ("let r = conn.execute_batch(SQL)?;", 1),
        ("client.batch_execute(SQL).await?;", 1),
        ("client.query(SQL, &[]).await?;", 1),
        ("client.query_opt(SQL, &[]).await?;", 1),
        ("client.simple_query(SQL).await?;", 1),
        ("query(SQL).execute(db).await?.rows_affected();", 1),
        ("let n = query(SQL).execute(db).await?.rows_affected();", 0),
        ("let rows = client.query(SQL, &[]).await?;", 0),
        ("client.query_one(SQL, &[]).await?;", 0),
    ] {
        let source = format!(
            "fn run() -> Result<(), E> {{ {} Ok(()) }}",
            code.replace("SQL", &format!("\"{sql}\""))
        );
        let output = persistence(ORDERS, &source, "");
        let found = report(output, 0)
            .iter()
            .filter(|d| d["rule"] == "domain-unchecked-update")
            .count();
        assert_eq!(found, expected, "{code}");
    }
}

#[test]
fn dialects_name_the_state_table_in_other_ways() {
    for (statement, missing) in [
        (
            "UPDATE [dbo].[orders] SET [a] = 1 WHERE [state] = @s",
            "version",
        ),
        (
            "UPDATE o SET o.a = 1 FROM orders o WHERE o.state = @s",
            "version",
        ),
        (
            "UPDATE o SET a = 1 FROM jobs j, orders AS o WHERE o.version = @v",
            "state",
        ),
        (
            "UPDATE o SET a = 1 FROM jobs j JOIN orders o ON o.id = j.id WHERE o.version = @v",
            "state",
        ),
        (
            "UPDATE o SET a = 1 FROM orders o JOIN orders c ON c.id = o.id WHERE o.state = c.state AND o.version = @v",
            "state",
        ),
        ("DELETE orders WHERE state = @s", "version"),
        (
            "UPDATE [my order_1] SET a = 1 FROM orders [my order_1] WHERE [my order_1].state = @s",
            "version",
        ),
        (
            "UPDATE orders SET a = 1 WHERE state = ANY(ARRAY[$1, state]) AND version = $2",
            "state",
        ),
        (
            "UPDATE orders SET a = 1 FROM orders WHERE state = other.state AND version = $1",
            "state",
        ),
        ("DELETE TOP (1) FROM orders WHERE state = @s", "version"),
        ("EXPLAIN DELETE FROM orders WHERE state = $1", "version"),
        (
            "EXPLAIN ANALYZE DELETE FROM orders WHERE state = $1",
            "version",
        ),
        (
            "EXPLAIN VERBOSE DELETE FROM orders WHERE state = $1",
            "version",
        ),
        ("BEGIN DELETE FROM orders WHERE state = @s", "version"),
    ] {
        let ds = report(persistence(ORDERS, &sql(statement), ""), 1);
        assert_eq!(ds.len(), 1, "{statement}: {ds:#?}");
        let message = ds[0]["message"].as_str().unwrap();
        assert!(
            message.ends_with(&format!(": {missing}")),
            "{statement}: {message}"
        );
    }
    for accepted in [
        "UPDATE o SET a = 1 FROM orders o WHERE o.state = @s AND o.version = @v",
        "UPDATE o SET a = 1 FROM orders o JOIN jobs j ON j.id = o.id WHERE o.state = j.state AND o.version = j.version",
        "UPDATE j SET a = 1 FROM jobs j JOIN orders o ON o.id = j.id",
        "UPDATE jobs j SET a = 1 FROM orders j",
        "UPDATE dbo.o SET a = 1 FROM orders o",
        "UPDATE o SET a = 1 WHERE id IN (SELECT id FROM orders o)",
        "DELETE orders WHERE [state] = @s AND [version] = @v",
        "DELETE orders from the list",
        "DELETE jobs (1) FROM orders WHERE state = $1",
        "DELETE orders",
        "UPDATE orders SET a = 1 WHERE state = states[1] AND version = (versions)[1]",
    ] {
        let ds = report(persistence(ORDERS, &sql(accepted), ""), 0);
        assert!(ds.is_empty(), "{accepted}: {ds:#?}");
    }
}

#[test]
fn every_alternative_of_a_condition_has_to_pin_the_guards() {
    for (condition, missing) in [
        ("state = 'a' OR state = 'b' AND version = $1", "version"),
        ("(state = 'a' OR id = $2) AND version = $1", "state"),
        ("(state = 'a' OR state = state) AND version = $1", "state"),
        ("state = 'a' OR", "state, version"),
        ("state = $1 || 'x' AND version = $2", "state, version"),
        ("state = 'a' XOR version = $1", "state, version"),
        (
            "CASE WHEN $1 THEN state = 'a' END AND version = $1",
            "state",
        ),
        (
            "state = CASE WHEN $1 THEN state ELSE 'a' END AND version = $1",
            "state",
        ),
        (
            "version = $1 AND id = CASE WHEN $2 THEN CASE WHEN a THEN 1 END AND state = 'a' END",
            "state",
        ),
        (
            "version = $1 AND id = CASE WHEN $2 AND state = 'a' AND b",
            "state",
        ),
        ("state IS other AND version = $1", "state"),
        ("state IS NOT 'a' AND version = $1", "state"),
    ] {
        let statement = format!("UPDATE orders SET a = 1 WHERE {condition}");
        let ds = report(persistence(ORDERS, &sql(&statement), ""), 1);
        assert_eq!(ds.len(), 1, "{condition}: {ds:#?}");
        let message = ds[0]["message"].as_str().unwrap();
        assert!(
            message.ends_with(&format!(": {missing}")),
            "{condition}: {message}"
        );
    }
    for condition in [
        "(state = 'a' OR state = 'b') AND version = $1",
        "state = 'a' AND version = $1 OR state = 'b' AND version = $2",
        "state <=> $1 AND version <=> $2",
        "state IS 'a' AND version IS ?",
        "id = CASE WHEN $3 OR b THEN 1 ELSE 2 END AND state = $1 AND version = $2",
        "state = CASE WHEN $3 THEN 'a' ELSE 'b' END AND version = $2",
        "state = CASE WHEN j.state = $1 THEN 'a' ELSE 'b' END AND version = $2",
    ] {
        let statement = format!("UPDATE orders SET a = 1 WHERE {condition}");
        let ds = report(persistence(ORDERS, &sql(&statement), ""), 0);
        assert!(ds.is_empty(), "{condition}: {ds:#?}");
    }
}

#[test]
fn a_report_has_to_be_read_and_not_only_returned() {
    let source = r#"
use tenkei::{campaign::{self, evaluate_async}, conformance, verification::isolation};
#[test]
fn run() -> Result<(), E> {
    conformance::replay(a, b)?; // BAD
    conformance::check(a, b).unwrap(); // BAD
    let _ = campaign::evaluate(a, b).map_err(E::Run)?; // BAD
    let _report: Report = campaign::evaluate(a, b)?; // BAD
    drop(campaign::verify_determinism(a, b)); // BAD
    evaluate_async(a, b).await.expect("runs"); // BAD
    isolation::audit(a)?; // BAD
    assert!(conformance::replay(a, b).is_ok()); // BAD
    assert!(ready && (conformance::replay(a, b).is_ok()), "{x}"); // BAD
    assert!(conformance::replay(a, b).is_ok() && ready); // BAD
    let passed = conformance::replay(a, b).is_ok(); // BAD
    let only_ran = conformance::replay(a, b);
    assert!(only_ran.as_ref().is_ok()); // BAD
    let report = conformance::replay(a, b)?;
    assert!(report.passed(), "{report:#?}");
    let first = conformance::replay(a, b);
    assert!(first.is_ok());
    assert!(first.unwrap().passed());
    let shown = conformance::replay(a, b);
    assert!(shown.is_ok(), "{shown:?}{shown:?}");
    assert!(conformance::replay(a, b)?.passed());
    assert!(conformance::replay(a, b).is_err());
    assert!(conformance::replay(a, b).is_ok() || ready);
    assert_eq!(campaign::evaluate(a, b)?.violation, None);
    campaign::run_campaign(a, b)?;
    campaign::replay(a, b)?;
    other::replay(a, b)?;
    log(conformance::replay(a, b));
    debug_assert!(conformance::replay(a, b).is_ok()); // BAD
    observe!(conformance::replay(a, b).is_ok());
    drop(other);
    Ok(())
}
mod globs {
    use tenkei::conformance::*;
    fn run() {
        replay(a, b).unwrap(); // BAD
        { let replay = other; replay(a, b).unwrap(); }
    }
}
"#;
    assert_eq!(
        lines(source, "--oracle", "unread-report", 1),
        marked(source)
    );
    assert!(report(lint(source, &["--production", "oracle.rs"]), 0).is_empty());
}

/// Lint one model for each case and compare whether anything was reported.
fn models(cases: &[(&str, &str)], status: i32, message: &str) {
    for (helpers, body) in cases {
        let source = format!(
            "use std::collections::*;\nuse std::time::{{Instant, SystemTime}};\n{helpers}\nfn model(commands: &[Value]) -> Plan {{ {body} }}"
        );
        let found = report(lint(&source, &["--model", "oracle.rs#model"]), status);
        assert_eq!(
            found.len(),
            usize::from(status == 1),
            "{source}\n{found:#?}"
        );
        for d in found {
            assert_eq!(d["rule"], "pure-model");
            assert!(
                d["message"].as_str().unwrap().contains(message),
                "{source}\n{d:#?}"
            );
        }
    }
}

#[test]
fn a_model_is_followed_through_methods_types_and_modules() {
    models(
        &[
            ("mod a { pub use rand; }", "a::rand::random::<u8>(); Plan"),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } } fn go(s: &(S)) { s.a() }",
                "go(other); Plan",
            ),
            (
                "struct S; impl S { fn step(&mut self) { now(); } } fn now() { SystemTime::now(); }",
                "let mut s = S; s.step(); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { self.b() } fn b(&self) { rand::random::<u8>(); } fn new() -> Self { S } }",
                "S::new().a(); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Self::b() } fn b() { Instant::now(); } }",
                "let s = S {}; s.a(); Plan",
            ),
            (
                "struct S(u8); impl S { fn a(&self) { Instant::now(); } }",
                "let s = S(1); s.a(); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } } fn go(s: &mut S) { s.a() }",
                "go(other); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } } fn make() -> Result<Box<S>, E> { x }",
                "let s = make()?; s.a(); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } } fn make() -> S { S }",
                "let s = make().clone(); (&*s).a(); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } fn next(&self) -> Self { S } }",
                "let s: S = x; let t = s.next(); t.a(); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } }",
                "items.iter().for_each(S::a); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } }",
                "items.iter().for_each(|s: &S| s.a()); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } }",
                "assert!(ready, \"{}\", S.a()); Plan",
            ),
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } }",
                "let all = vec![S.a(); 2]; Plan",
            ),
            (
                "struct C; impl C { fn t(&self) { Instant::now(); } } struct S { c: C }",
                "let s = S { c: C }; s.c.t(); Plan",
            ),
            (
                "struct C; impl C { fn t(&self) { Instant::now(); } } struct S(u8, C);",
                "let s = S(1, C); s.1.t(); Plan",
            ),
            (
                "enum S { A } impl S { fn next(self) { Instant::now(); } }",
                "let s = S::A; s.next(); Plan",
            ),
            (
                "struct S; impl Default for S { fn default() -> S { Instant::now(); S } }",
                "S::default(); Plan",
            ),
            (
                "mod helpers { use std::time::SystemTime; pub fn now() { SystemTime::now(); } }",
                "helpers::now(); Plan",
            ),
            (
                "mod helpers { use std::time::SystemTime; pub fn now() { SystemTime::now(); } } use helpers::now;",
                "now(); Plan",
            ),
            (
                "mod helpers { use super::*; pub fn now() { Instant::now(); } } use helpers::*;",
                "now(); Plan",
            ),
            (
                "mod a { pub mod b { pub fn now() { super::super::tick(); } } pub use b::now as later; } fn tick() { Instant::now(); }",
                "a::later(); Plan",
            ),
            (
                "mod a { pub fn now() { crate::tick(); } } fn tick() { Instant::now(); }",
                "self::a::now(); Plan",
            ),
            ("type Clock = Instant;", "Clock::now(); Plan"),
            ("const NOW: fn() -> Instant = Instant::now;", "NOW(); Plan"),
            (
                "static START: LazyLock<Instant> = LazyLock::new(Instant::now);",
                "observe(*START); observe(*START); Plan",
            ),
            (
                "lazy_static! { static ref START: Instant = Instant::now(); }",
                "observe(*START); Plan",
            ),
            ("", "std::thread::current().id(); Plan"),
            ("", "hash_map::RandomState::new(); Plan"),
        ],
        1,
        "into the driver",
    );
    models(
        &[
            (
                "struct S; impl S { fn a(&self) { Instant::now(); } }",
                "let s = S; (!s).a(); Plan",
            ),
            (
                "mod a { pub use super::b::x; } mod b { pub use super::a::x; }",
                "a::x(); Plan",
            ),
            (
                "struct S; impl S { fn step(&self) {} fn driver(&self) { Instant::now(); } }",
                "S.step(); Plan",
            ),
            (
                "struct S; impl S { fn step(&self) {} } struct D; impl D { fn step(&self) { Instant::now(); } }",
                "let s = S; s.step(); Plan",
            ),
            (
                "struct D; impl D { fn push(&self) { Instant::now(); } }",
                "let mut items = vec![]; items.push(1); Plan",
            ),
            (
                "struct D; impl D { fn a(&self) { Instant::now(); } }",
                "let d = D; for d in items { d.a(); } Plan",
            ),
            (
                "struct D; impl D { fn a(&self) { Instant::now(); } }",
                "let d = D; items.map(|d| d.a()); Plan",
            ),
            (
                "mod helpers { pub fn now() { Instant::now(); } pub fn pure() {} }",
                "helpers::pure(); Plan",
            ),
            (
                "mod helpers { pub fn now() { Instant::now(); } }",
                "let now = || 1; now(); Plan",
            ),
            ("fn again() { model(x); }", "again(); Plan"),
            (
                "use crate::other::missing; mod other {}",
                "missing(); Self::x(); super::super::y(); Plan",
            ),
        ],
        0,
        "",
    );
}

#[test]
fn a_model_in_a_test_module_sees_the_items_around_it() {
    let source = r#"
use std::time::Instant as Clock;
fn now() {
    Clock::now(); // BAD
}
mod tests {
    use super::*;
    fn model() {
        now();
        Clock::now(); // BAD
    }
}
"#;
    let found: Vec<_> = report(lint(source, &["--model", "oracle.rs#tests::model"]), 1)
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(found, marked(source));
}

#[test]
fn a_model_keeps_no_state_between_histories() {
    models(
        &[
            (
                "static N: (u8, AtomicU64) = (1, AtomicU64::new(0));",
                "N.1.fetch_add(1, SeqCst); Plan",
            ),
            (
                "static N: AtomicU64 = AtomicU64::new(0);",
                "N.fetch_add(1, SeqCst); Plan",
            ),
            (
                "static N: LazyLock<Mutex<Vec<u8>>> = LazyLock::new(Default::default);",
                "N.lock(); Plan",
            ),
            ("static mut N: u8 = 0;", "unsafe { N += 1 }; Plan"),
            (
                "mod m { pub static mut N: u8 = 0; }",
                "unsafe { m::N += 1 }; Plan",
            ),
            (
                "thread_local! { static A: u8 = 1; static N: RefCell<u8> = RefCell::new(0); }",
                "A.with(f); N.with(f); Plan",
            ),
            (
                "lazy_static::lazy_static! { static ref N: Mutex<u8> = Mutex::new(0); }",
                "N.lock(); Plan",
            ),
            (
                "fn id() -> u64 { static N: AtomicU64 = AtomicU64::new(0); N.fetch_add(1, SeqCst) }",
                "id(); Plan",
            ),
            ("fn id() -> u64 { static mut N: u64 = 0; 1 }", "id(); Plan"),
            (
                "fn id() -> u64 { thread_local!(static N: Cell<u64> = Cell::new(0)); 1 }",
                "id(); Plan",
            ),
        ],
        1,
        "N keeps its value between histories",
    );
    models(
        &[
            ("static N: AtomicU64 = AtomicU64::new(0);", "Plan"),
            (
                "static N: &[u8] = &[1]; const M: u8 = 1;",
                "N.len(); M; Plan",
            ),
            (
                "static N: LazyLock<Regex> = LazyLock::new(|| Regex::new(x));",
                "N.is_match(x); Plan",
            ),
            (
                "fn id() { static N: [u8; 1] = [1]; thread_local!(static M: u8 = 1); other!(static O: Mutex<u8> = x); }",
                "id(); Plan",
            ),
            (
                "static N: AtomicU64 = AtomicU64::new(0);",
                "let N = 1; N.max(2); Plan",
            ),
        ],
        0,
        "",
    );
}

#[test]
fn a_model_does_not_expose_the_order_of_a_hash_table() {
    models(
        &[
            (
                "",
                "let mut m = HashMap::new(); let out: Vec<_> = m.iter().map(f).collect(); Plan(out)",
            ),
            (
                "",
                "let m: HashSet<u8> = x; Plan(m.iter().cloned().collect::<Vec<_>>())",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; for (k, v) in &m { out.push(k); } Plan",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; for k in m.keys() { text.push_str(k); } Plan",
            ),
            (
                "",
                "let m = commands.iter().collect::<HashSet<_>>(); let first = m.iter().next(); Plan",
            ),
            (
                "struct S { m: HashMap<u8, u8> } impl S { fn out(&self) -> Vec<u8> { self.m.values().cloned().collect() } }",
                "let s = S { m: x }; Plan(s.out())",
            ),
            (
                "fn out(m: &std::collections::hash_map::HashMap<u8, u8>) -> String { m.values().collect() }",
                "out(&m); Plan",
            ),
            (
                "fn out(m: Arc<HashMap<u8, u8>>) { m.iter().last(); }",
                "out(&m); Plan",
            ),
        ],
        1,
        "order of a hash table",
    );
    models(
        &[
            (
                "",
                "let m: HashMap<u8, u8> = x; for v in m.values() { total.add(v); } Plan",
            ),
            (
                "",
                "let m: BTreeMap<u8, u8> = x; for k in &m { out.push(k); } let v: Vec<_> = m.iter().collect(); Plan",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; m.get(&1); m.len(); let b: BTreeMap<_, _> = m.iter().collect(); Plan",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; let n: u8 = m.values().sum(); m.values().max(); Plan",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; let mut v: Vec<_> = m.iter().collect(); v.sort(); Plan(v)",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; let mut v = m.iter().collect::<Vec<_>>(); v.sort_by_key(f); Plan(v)",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; for v in m.values() { total += v; } Plan",
            ),
            (
                "",
                "let m: HashMap<u8, u8, Fixed> = x; let v: Vec<_> = m.iter().collect(); Plan(v)",
            ),
            (
                "",
                "let m: HashSet<u8, Fixed> = x; let v: Vec<_> = m.iter().collect(); Plan(v)",
            ),
            (
                "fn out(m: Option<HashMap<u8, u8>>) { m.iter().next(); }",
                "out(m); Plan",
            ),
            (
                "",
                "let m: HashMap<u8, u8> = x; let v: Vec<_> = m.get(k).into_iter().collect(); Plan(v)",
            ),
        ],
        0,
        "",
    );
}

#[test]
fn a_model_does_not_read_the_file_system_through_a_path() {
    models(
        &[
            ("", "std::path::Path::new(\"x\").exists(); Plan"),
            (
                "use std::path::PathBuf; fn read(p: &PathBuf) { p.read_dir(); }",
                "read(p); Plan",
            ),
            (
                "use std::path::Path; fn read(p: Option<&Path>) { p.unwrap().is_file(); }",
                "read(p); Plan",
            ),
        ],
        1,
        "reads the file system",
    );
    models(
        &[
            (
                "use std::path::Path;",
                "Path::new(\"x\").join(\"y\"); known.exists(); Plan",
            ),
            (
                "struct S; impl S { fn exists(&self) {} fn elapsed(&self) {} }",
                "S.exists(); S.elapsed(); Plan",
            ),
        ],
        0,
        "",
    );
    models(
        &[("", "other!({ at: start.elapsed() }); Plan")],
        1,
        "elapsed() reads the clock",
    );
    models(
        &[
            ("", "other!({ at: self.elapsed() }); Plan"),
            ("", "other!({ at: start.elapsed(1), elapsed() }); Plan"),
            ("", "quote!(start.elapsed()); Plan"),
        ],
        0,
        "",
    );
}

#[test]
fn probes_are_found_in_fields_locks_and_options() {
    let source = r#"
use std::{fs, sync::{Arc, Mutex}};
use tenkei::probe::Probes;
struct Service { probes: Probes, shared: Arc<Mutex<Probes>>, maybe: Option<Probes>, log: Recorder, logs: Vec<Recorder>, list: Vec<Probes>, other: Option<Recorder> }
mod nested { use tenkei::probe::Probes as P; struct Inner { deep: P } }
impl Service {
    fn run(&mut self, lock: Arc<Mutex<Probes>>) {
        self.probes.record(name, true); // BAD
        self.shared.lock().unwrap().record(name, true); // BAD
        self.inner.deep.record(name, true); // BAD
        if let Some(probes) = &mut self.maybe { probes.record(name, true); } // BAD
        if let Some(probes) = self.maybe.as_mut() { probes.record(name, true); } // BAD
        if let Some(log) = &mut self.log { log.record(name, true); }
        if let Pair(a, b) = &mut self.maybe { a.record(name, true); }
        self.maybe.as_mut()?.record(name, true); // BAD
        let mut guard = lock.lock().unwrap();
        guard.record(name, true); // BAD
        self.log.record(name, true);
        self.logs.record(name, true);
        self.list.record(name, true);
        self.other.record(name, true);
        self.probes.count().record(name, true);
        self.0.record(name, true);
        probes().record("todo#site", true); // BAD
        span.record("todo#site", true, 1);
        span.record("todo", true);
        span.record("http.status#code", 1);
        span.count("todo#site", true);
    }
}
"#;
    let found = lines(source, "--production", "probe-form", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn a_probe_condition_does_not_change_the_state_that_it_observes() {
    let conditions = [
        "items.pop().is_some() // BAD",
        "self.seen.insert(1) // BAD",
        "self.seen.lock().unwrap().insert(1) // BAD",
        "self.items.next().is_some() // BAD",
        "self.slot.take().is_some() // BAD",
        "self.slot.replace(1).is_some() // BAD",
        "(*items).remove(0) == 1 // BAD",
        "rows[0].pop_front().is_some() // BAD",
        "self.count.fetch_add(1, SeqCst) == 0 // BAD",
        "self.count.swap(1, SeqCst) == 0 // BAD",
        "channel().try_recv().is_ok() // BAD",
        "std::fs::remove_file(path).is_ok() // BAD",
        "std::process::Command::new(path).status().is_ok() // BAD",
        "std::env::set_var(a, b) == () // BAD",
        "std::fs::exists(path)",
        "std::fs::read_to_string(path).is_ok()",
        "items.iter().next().is_some()",
        "items.iter().take(1).count() == 1",
        "items.clone().pop().is_some()",
        "name.replace(a, b) == b",
        "self.count.load(SeqCst) == 0",
        "self.items.take(1).count() == 1",
        "self.items.lock().unwrap().len() == 1",
        "self.slot.as_ref().is_some()",
    ]
    .map(|condition| {
        let (condition, mark) = condition.split_once(" // ").unwrap_or((condition, ""));
        format!("#[cfg(debug_assertions)] probes.record(\"todo#x\", {condition}); // {mark}")
    })
    .join("\n");
    let source =
        format!("use tenkei::probe::Probes;\nfn run(probes: &mut Probes) {{\n{conditions}\n}}\n");
    let found = lines(&source, "--production", "probe-form", 1);
    assert_eq!(found, marked(&source));
}

#[test]
fn dropped_row_counts_are_found_in_loops_results_and_macros() {
    let update = "UPDATE orders SET a = 1 WHERE state = $1 AND version = $2";
    let source = r#"
async fn run() -> Result<(), E> {
    for sql in ["SQL", "DELETE FROM jobs"] { query(sql).bind(1).execute(db)?; } // BAD
    for (sql, id) in [("SQL", 1)] { query(sql).execute(db)?; } // BAD
    for sql in ["SQL"] { total += query(sql).execute(db)?; }
    query("SQL").execute(db).await.inspect_err(log)?; // BAD
    query("SQL").execute(db).await.or_else(retry)?; // BAD
    query("SQL").execute(db).await.wrap_err("x")?; // BAD
    query("SQL").execute(db).await.into_diagnostic()?; // BAD
    timeout(limit, query("SQL").execute(db)).await??; // BAD
    retry(limit, query("SQL").execute(db)).await??;
    timeout(limit, count(query("SQL").execute(db))).await??;
    let Ok(_) = query("SQL").execute(db).await else { return }; // BAD
    let Ok(done) = query("SQL").execute(db).await else { return };
    client.execute_raw("SQL", []).await?; // BAD
    client.execute_typed("SQL", []).await?; // BAD
    query("SQL").execute(db).await.map(drop)?; // BAD
    query("SQL").execute(db).await.map(check)?;
    Ok(())
}
async fn results() -> Result<(), E> {
    let result = query("SQL").execute(db).await;
    result?; // BAD
    let result = query("SQL").execute(db).await;
    if let Err(e) = result { return Err(e); } // BAD
    let result = query("SQL").execute(db).await;
    log!("{result:?}");
    result?;
    let result = query("SELECT 1").execute(db).await;
    result?;
    let statement = conn.prepare("SQL")?;
    statement.execute([])?; // BAD
    { let statement = other(); statement.execute([])?; }
    Ok(())
}
async fn rows() -> Result<(), E> {
    let row = query("SQL RETURNING id").fetch_one(db).await?;
    query("INSERT INTO log VALUES ($1)").bind(row.id).execute(db).await?;
    for row in client.query("SQL RETURNING id", []).await? {
        query("INSERT INTO log VALUES ($1)").bind(row.id).execute(db).await?;
    }
    Ok(())
}
fn mysql(conn: C) -> Result<bool, E> {
    conn.exec_drop("SQL", ())?;
    Ok(conn.affected_rows() == 1)
}
fn mysql_unread(conn: C) -> Result<(), E> {
    conn.exec_drop("SQL", ())?; // BAD
    conn.query_drop("SQL") // BAD
}
impl Store {
    fn sqlite(conn: C) -> Result<bool, E> {
        conn.execute("SQL", ())?;
        Ok(conn.changes() == 1)
    }
    fn unread(conn: C) -> Result<(), E> {
        conn.execute("SQL", ())?; // BAD
        Ok(())
    }
    #[cfg(test)]
    fn reset(conn: C) -> Result<(), E> {
        conn.execute("SQL", ())?;
        Ok(())
    }
}
fn spawned() {
    spawn!("name", async move {
        match query("SQL").execute(db).await { // BAD
            Ok(_) => done(),
            Err(e) => failed(e),
        }
        let count = query("SQL").execute(db).await?;
    });
    spawn!(move || query("SQL").execute(db).map(|_| ())); // BAD
    log!("UPDATE orders " + "SET a = 1 WHERE state = $1 AND version = $2", { 1 });
}
"#
    .replace("SQL", update);
    let output = report(persistence(ORDERS, &source, ""), 0);
    let found: Vec<_> = output
        .iter()
        .map(|d| {
            assert_eq!(d["rule"], "domain-unchecked-update", "{d:#?}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(found, marked(&source), "{output:#?}");
}

#[test]
fn newtypes_are_found_behind_pointers_and_beside_markers() {
    let source = r#"
pub struct Name(String);
pub struct Open(pub Arc<str>); // BAD
pub struct Nested(pub Box<Box<str>>); // BAD
pub struct Borrowed<'a>(pub &'a str); // BAD
pub struct Copied<'a>(pub Cow<'a, str>); // BAD
pub struct Id<T>(pub u64, PhantomData<T>); // BAD
pub struct Named { marker: PhantomData<u8>, pub value: String } // BAD
pub(self) struct Private(pub(self) String);
pub struct Code(pub &'static str);
pub struct Shared(pub Arc<Config>);
pub struct Marker(pub PhantomData<u8>);
pub struct Plain(pub String, pub String);
"#;
    let found = lines(source, "--domain", "domain-private-field", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn derives_that_build_or_change_a_newtype_are_reported() {
    let source = r#"
#[derive(Deserialize)] struct A(Box<str>); // BAD
#[derive(Deserialize)] struct B<T>(u64, PhantomData<T>); // BAD
#[derive(derive_more::From)] struct C(String); // BAD
#[derive(Constructor)] struct D(String); // BAD
#[derive(new)] struct E(String); // BAD
#[derive(FromStr)] struct F(String); // BAD
#[derive(DerefMut)] struct G(String); // BAD
#[derive(AsMut)] struct H(String); // BAD
#[derive(BorshDeserialize)] struct I(String); // BAD
#[derive(Into, Display, Deref, AsRef, Serialize, Clone)] struct J(String);
#[derive(Deserialize, From)] struct Plain { a: String, b: String }
#[derive(Deserialize)] struct K(#[serde(deserialize_with = "parse")] String);
#[derive(Deserialize)] struct L(#[serde(with = "parse")] String);
#[derive(Deserialize)] struct M(#[serde(rename = "parse")] String); // BAD
#[derive(Deserialize)] struct N(#[cfg_attr(unix, serde(with = "parse"))] String); // BAD
#[derive(Deserialize)] #[serde(with = "parse")] struct O(String); // BAD
fn local() { #[derive(Deserialize)] struct P(String); } // BAD
"#;
    let found = lines(source, "--domain", "domain-derive", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn conversions_from_checked_types_are_checked_construction() {
    let source = r#"
struct Name(String);
struct Email(String);
struct Id<T>(u64, PhantomData<T>);
struct Row { name: String, age: u8 }
enum Kind { A, B(Email) }
enum Raw { A(String) }
impl From<&str> for Name {} // BAD
impl<T: Into<String>> From<T> for Name {} // BAD
impl From<u64> for Id<u8> {} // BAD
impl From<Row> for Name {} // BAD
impl From<Raw> for Name {} // BAD
impl From<Vec<String>> for Name {} // BAD
impl From<(Email, String)> for Name {} // BAD
impl From<HashMap<Email, String>> for Name {} // BAD
impl FromIterator<char> for Name {} // BAD
impl From<Email> for Name {}
impl From<&Email> for Name {}
impl From<Kind> for Name {}
impl From<Id<u8>> for Name {}
impl From<Vec<Email>> for Name {}
impl From<&[Email]> for Name {}
impl From<[Email; 2]> for Name {}
impl From<(Email, Kind)> for Name {}
impl From<Name> for Row {}
impl Display for Name {}
"#;
    let found = lines(source, "--domain", "domain-impl", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn functions_that_wrap_raw_values_are_reported() {
    let source = r#"
struct Name(String);
struct Email(String);
struct Tag { value: String }
struct Id<T>(u64, PhantomData<T>);
struct Row { name: String, age: u8 }
impl Name {
    pub fn boxed(s: String) -> Box<Self> { todo!() } // BAD
    pub fn shared(s: String) -> Arc<Name> { todo!() } // BAD
    pub fn mixed(email: &Email, s: String) -> Self { todo!() } // BAD
    pub fn all(names: Vec<String>) -> Self { todo!() } // BAD
    pub fn of(email: &Email) -> Self { todo!() }
    pub fn joined(names: &[Self]) -> Self { todo!() }
    pub fn lower(&self, s: String) -> Self { todo!() }
    pub unsafe fn new_unchecked(s: String) -> Self { todo!() }
    pub(self) fn private(s: String) -> Self { todo!() }
    pub fn tag(s: String) -> Tag { Tag { value: s } } // BAD
    pub fn len(&self) -> usize { self.0.len() }
}
impl<T> Id<T> { pub fn new(v: u64) -> Self { todo!() } } // BAD
impl Row {
    pub fn new(name: String) -> Self { Self { name, age: 0 } }
    pub fn name(&self, s: &str) -> Name { Name(s.to_owned()) } // BAD
    fn hidden(s: String) -> Name { Name(s) }
    #[cfg(test)] pub fn fixture(s: String) -> Name { Name(s) }
}
pub fn a(s: String) -> Name { Name(s) } // BAD
pub fn b(s: u64) -> Id<u8> { Id(s, PhantomData) } // BAD
pub fn c(s: u64) -> Id<u8> { return Id(s, std::marker::PhantomData); } // BAD
pub fn d(s: &str) -> Name { Name(String::from(s)) } // BAD
pub fn e(s: impl Into<String>) -> Name { Name((&s).into()) } // BAD
pub fn f(s: &str) -> Box<Name> { Name(Arc::new(s)) } // BAD
fn inner(s: String) -> Name { Name(s) }
pub unsafe fn unchecked(s: String) -> Name { Name(s) }
#[cfg(test)] pub fn fixture(s: String) -> Name { Name(s) }
pub fn load(s: String) -> Name { find(s) }
pub fn other(s: String) -> Name { Draft(s) }
pub fn known(email: Email) -> Name { Name(email) }
pub fn measured(s: &str) -> Name { Name(s.len()) }
pub fn second(s: String, t: Kind) -> Name { Name(t) }
pub fn clean(s: &str) -> Name { Name(trim(s)) }
pub fn parsed(s: &str) -> Name { Name(Text::from(s)) }
pub fn cut(s: &str) -> Name { Name(String::cut(s)) }
pub fn fixed(s: &str) -> Name { Name(String::from("x")) }
pub fn two(s: String) -> Name { Name(s, 1) }
pub fn rest(s: String) -> Tag { Tag { value: s, ..base() } }
pub fn checked(s: String) -> Name { assert!(valid(&s)); Name(s) }
pub fn nothing(s: String) { drop(s) }
"#;
    let found = lines(source, "--domain", "domain-constructor", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn parsing_that_only_copies_its_input_is_unchecked() {
    let source = r#"
struct Name(String);
impl FromStr for Name {
    type Err = Invalid;
    fn from_str(s: &str) -> Result<Self, Invalid> { Ok(Self(s.to_owned())) } // BAD
}
struct Label(Arc<str>);
impl TryFrom<&str> for Label {
    type Error = Invalid;
    fn try_from(s: &str) -> Result<Self, Invalid> { Ok(Self(Arc::from(s))) } // BAD
}
struct Count(u32);
impl FromStr for Count {
    type Err = Invalid;
    fn from_str(s: &str) -> Result<Self, Invalid> { Ok(Self(s.parse()?)) }
}
struct Free(String);
impl FromStr for Free {
    type Err = Infallible;
    fn from_str(s: &str) -> Result<Self, Infallible> { Ok(Self(s.to_owned())) }
}
"#;
    let found = lines(source, "--domain-design", "domain-unchecked-try-from", 0);
    assert_eq!(found, marked(source));
}

#[test]
fn an_oracle_has_to_read_the_verdict_of_its_report() {
    let source = r#"
use tenkei::{campaign::{self, calibrate, evaluate, run_campaign}, compare, conformance::{check, replay}, oracle_test, registry::HistoryRoute};
use std::collections::hash_map::RandomState;
oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t1() { assert!(replay(l, h, &[], d).is_ok()); } } // BAD
tenkei::oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t4() -> Result<(), E> { evaluate(l, h, m, d)?; Ok(()) } } // BAD
oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t6() { assert!(replay(l, h, &[], d).unwrap().passed()); } }
#[test] fn u1() { let _ = run_campaign(l, h, m, d, r); } // BAD
#[test] fn u2() { run_campaign(l, h, m, d, r).ok(); } // BAD
#[test] fn u3() { drop(campaign::run_campaign(l, h, m, d, r)); } // BAD
#[test] fn u4() { let _ = compare(l, &a, &b); } // BAD
#[tokio::test] async fn u5() { let _ = campaign::run_campaign_async(l, h, m, d, r).await; } // BAD
#[test] fn u6() { let _ = calibrate(l, h, w, m, d, x); } // BAD
#[test] fn u7() { run_campaign(l, h, m, d, r).unwrap(); }
#[test] fn u8() { let _ = run_campaign(l, h, m, d, r).unwrap(); }
#[test] fn u9() -> R { run_campaign(l, h, m, d, r)?; Ok(()) }
#[test] fn u10() { assert!(run_campaign(l, h, m, d, r).is_ok()); }
#[test] fn u11() { if let Err(e) = replay(l, h, &[], d) { panic!("{e}"); } } // BAD
#[test] fn u12() { match replay(l, h, &[], d) { Ok(_) => {} Err(e) => panic!("{e}") } } // BAD
#[test] fn u13() { assert!(matches!(replay(l, h, &[], d), Ok(_))); } // BAD
#[test] fn u14() { assert!(!evaluate(l, h, m, d).is_err()); } // BAD
#[test] fn u15() { assert_eq!(evaluate(l, h, m, d).is_ok(), true); } // BAD
#[test] fn u16() { let Ok(_) = evaluate(l, h, m, d) else { panic!() }; } // BAD
#[test] fn u17() { match replay(l, h, &[], d) { Ok(r) => assert!(r.passed()), Err(e) => panic!("{e}") } }
#[test] fn u18() { if let Err(e) = run_campaign(l, h, m, d, r) { panic!("{e:?}"); } }
#[test] fn u19() { let e = evaluate(l, h, m, d).unwrap(); assert_eq!(e.reach["x"], 1); } // BAD
#[test] fn u20() { let e = evaluate(l, h, m, d).unwrap(); assert_eq!(e.reach["x"], 1); assert!(e.violation.is_none()); }
#[test] fn u21() { let r = replay(l, h, &[], d).unwrap(); assert_eq!(r.histories, 3); assert!(r.states.total > 2); } // BAD
#[test] fn u22() { let r = replay(l, h, &[], d).unwrap(); assert_eq!(r.matched, r.histories); }
#[test] fn u23() { assert_eq!(replay(l, h, &[], d).unwrap().histories, 3); } // BAD
#[test] fn u24() { assert_eq!(evaluate(l, h, m, d).unwrap().violation, None); }
#[test] fn u25() { let r = replay(l, h, &[], d).unwrap(); show(&r); assert_eq!(r.histories, 1); }
#[test] fn u26() { for h in hs { let e = evaluate(l, h, m, d).unwrap(); merge(&mut all, e.reach); } } // BAD
fn run() -> Report { replay(l, h, &[], d).unwrap() }
#[test] fn u27() { let _ = run(); } // BAD
#[test] fn u28() { assert!(run().passed()); }
#[test] fn u29() { let Evaluation { reach, .. } = evaluate(l, h, m, d).unwrap(); show(reach); } // BAD
#[test] fn u30() { let Evaluation { reach, violation } = evaluate(l, h, m, d).unwrap(); show(reach, violation); }
#[test] fn v1() { let _ = run().histories; } // BAD
#[test] fn v2() { match replay(l, h, &[], d) { Ok(_) => panic!("must fail"), Err(e) => show(e) } }
#[test] fn v3() { if let Err(e) = replay(l, h, &[], d) { show(e); } else { panic!(); } }
#[test] fn v4() { assert!(replay(l, h, &[], d).is_err()); }
#[test] fn v5() { assert!(run_campaign(l, h, m, d, r).is_err()); }
#[test] fn v6() { let _ = run_campaign(l, h, m, d, r).map_err(|e| show(e)); } // BAD
#[test] fn v7() { if let Ok(_) = replay(l, h, &[], d) { ok(); } } // BAD
#[test] fn v8() { if let Ok(r) = replay(l, h, &[], d) { show(r); } }
#[test] fn v9() { let _ = law().is_ok(); }
#[test] #[should_panic] fn v10() { panic!("x"); }
#[test] fn v11() { let _guard = setup(); law(); return; }
#[test] fn v12() { let all: Vec<_> = hs.iter().map(|h| evaluate(l, h, m, d).unwrap().reach).collect(); show(all); } // BAD
#[test] fn v13() { let r = replay(l, h, &[], d).unwrap(); let r = show(r); assert!(r.reach > 1); }
#[test] fn v14() { let _ = calibrate(l, h, w, m, d, x).ok(); } // BAD
#[test] fn v15() { let result = run_campaign(l, h, m, d, r); result.unwrap(); }
#[test] fn v16() { drop(law()); drop(run_campaign(l, h, m, d, r).unwrap()); }
#[test] fn v17() { assert!(x.is_ok() && !replay(l, h, &[], d).is_err()); } // BAD
#[test] fn v18() { assert!(!replay(l, h, &[], d).is_ok()); }
#[test] fn v19() { assert!(-replay(l, h, &[], d).is_err()); }
#[test] fn v20() { assert_eq!(true, replay(l, h, &[], d).is_ok()); } // BAD
#[test] fn v21() { assert_eq!(false, replay(l, h, &[], d).is_ok()); }
#[test] fn v22() { assert!(matches!(replay(l, h, &[], d), Ok(r) if r.passed())); }
#[test] fn v23() { assert!(matches!(replay(l, h, &[], d), Err(_))); }
#[test] fn v24() { if let Ok(_) = replay(l, h, &[], d) { unreachable!(); } }
#[test] fn v25() { match replay(l, h, &[], d) { Ok(_) => { panic!("x") } Err(_) => {} } }
#[test] fn v26() { match replay(l, h, &[], d) { Err(e) => panic!("{e}"), Ok(r) => show(r), } }
#[test] fn v27() { match evaluate(l, h, m, d).unwrap() { Evaluation { violation: Some(v), .. } => show(v), _ => {} } }
#[test] fn v28() { let Evaluation { violation: _, reach } = evaluate(l, h, m, d).unwrap(); show(reach); } // BAD
#[test] fn v29() { show((&evaluate(l, h, m, d).unwrap()).reach); } // BAD
#[test] fn v30() { let e: Evaluation = evaluate(l, h, m, d).unwrap(); show(e.reach); } // BAD
#[test] fn v31() { let (e, n) = evaluate(l, h, m, d).unwrap(); show(e.reach); }
#[test] fn v32() { assert_eq!(law().histories, 3); }
#[test] fn v33() { let r = law(); assert_eq!(r.histories, 3); }
#[test] fn w1() { evaluate(l, h, m, d); } // BAD
#[test] fn w2() { let r = replay(l, h, &[], d).unwrap(); } // BAD
#[test] fn w3() { match replay(l, h, &[], d) { Ok(_) => println!("ran"), Err(e) => panic!("{e}") } } // BAD
#[test] fn w4() { assert!(contains!(replay(l, h, &[], d), Ok(_))); }
#[test] fn w5() { assert_eq!(ready()); assert_eq!(true); }
#[test] fn w6() {
    match replay(l, h, &[], d) {
        Err(e) => panic!("{e}"),
        Ok(_) => {} // BAD
    }
}
mod helpers {
    fn last() -> Report { middle() }
    fn middle() -> Report { return tenkei::conformance::replay(l, h, &[], d).unwrap(); }
    fn verdict() -> Result<R, E> { tenkei::campaign::run_campaign(l, h, m, d, r) }
    fn text() -> String { String::new() }
    fn done() { tenkei::conformance::replay(l, h, &[], d).unwrap().passed(); }
    #[test] fn h1() { drop(last()); } // BAD
    #[test] fn h2() { let _ = verdict(); } // BAD
    #[test] fn h3() { let _ = text(); let _ = done(); let _ = other::last(); }
    mod tests { use super::*; #[test] fn h4() { let _ = super::last(); } } // BAD
    mod hides { fn last() -> u8 { 1 } #[test] fn h5() { let _ = last(); let _ = self::last(); } }
}
"#;
    let found = lines(source, "--oracle", "unread-report", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn an_oracle_that_cannot_fail_enforces_no_law() {
    let source = r#"
use tenkei::{campaign::{self, calibrate, evaluate, run_campaign}, compare, conformance::{check, replay}, oracle_test, registry::HistoryRoute};
use std::collections::hash_map::RandomState;
oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t2() { } } // BAD
#[test] fn e1() { assert!(true); } // BAD
#[test] fn e2() { println!("ok"); } // BAD
#[test] fn e3() { return; } // BAD
#[test] fn e4() { todo_list(); }
#[test] fn e5() { assert_eq!(1, 1); } // BAD
#[test] fn e6() { compare(l, &a, &a).unwrap(); } // BAD
#[test] fn e7() { compare(l, &run(), &run()).unwrap(); }
#[test] fn e8() { let x = 1; } // BAD
#[test] fn e9() -> Result<(), E> { Ok(()) } // BAD
#[test] fn e10() { { } } // BAD
#[test] fn e11() { assert!(LIMIT > 3); }
#[test] fn e12() { unimplemented!() }
#[test] fn e13() { type _T = Stream<u8>; }
#[test] fn e14() { use std::fmt; } // BAD
#[test] fn e15() { eprintln!("{}", law()); }
#[test] fn e16() { assert!(false); }
#[test] fn e17() { assert_eq!(1, two()); }
#[test] fn e18() { compare(l, &a, &a).unwrap(); law(); }
#[test] fn e19() { compare(l, &a, &b).unwrap(); }
#[test] fn e20() -> Result<(), E> { Ok(law()) }
#[test] fn e21() { let x = law(); }
#[test] fn e22() { let x: u8; assert_eq!(-1, &1); } // BAD
#[test] fn e23() { law!(); }
#[test] fn e24() { expect!(true); }
"#;
    let found = lines(source, "--oracle", "no-unit-test", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn an_oracle_that_never_runs_its_law_is_disabled() {
    let source = r#"
use tenkei::{campaign::{self, calibrate, evaluate, run_campaign}, compare, conformance::{check, replay}, oracle_test, registry::HistoryRoute};
use std::collections::hash_map::RandomState;
#[cfg(any())] oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t3() { law(); } } // BAD
#[cfg(any())] mod off { oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t7() { law(); } } } // BAD
#[test] fn d1() { return; law(); } // BAD
#[rstest] #[ignore] fn d2() { law(); } // BAD
#[wasm_bindgen_test] #[ignore] fn d3() { law(); } // BAD
#[test_case(1)] #[ignore] fn d4(x: u8) { law(); } // BAD
#[cfg(false)] #[test] fn d5() { law(); } // BAD
#[test] fn d6() { if true { return; } law(); } // BAD
#[test] fn d7() { if done() { return; } law(); }
#[test] #[cfg(unix)] fn d8() { law(); }
#[test] fn d9() { println!("skip"); return; law(); } // BAD
#[test] fn d10() { law(); return; }
#[test] fn d11() { if false { return; } law(); }
#[test] fn d14() { if true { return; } }
#[test] fn d12() { if true { law(); } law(); }
#[test] #[cfg(not(true))] fn d13() { law(); }
"#;
    let found = lines(source, "--oracle", "no-disabled", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn properties_outside_a_campaign_are_reported() {
    let source = r#"
use tenkei::{campaign::{self, calibrate, evaluate, run_campaign}, compare, conformance::{check, replay}, oracle_test, registry::HistoryRoute};
use std::collections::hash_map::RandomState;
#[test_strategy::proptest] fn p1(x: u8) { law(); } // BAD
#[proptest::property_test] fn p2(x: u8) { law(); } // BAD
#[test] fn p3() { quickcheck::quickcheck(law as fn(u8) -> bool); } // BAD
#[test] fn p4() { bolero::check!().for_each(|x| law(x)); } // BAD
#[test] fn p5() { arbtest::arbtest(|u| law(u)); } // BAD
#[test] fn p6() { TestRunner::new(config()).run(&strategy(), |x| law(x)).unwrap(); }
fn p7() { quickcheck(law); show(QuickCheck::new().quickcheck(law)); } // BAD
"#;
    let found = lines(source, "--oracle", "oracle-property-only", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn a_fixed_seed_must_not_come_from_randomness_or_a_clock() {
    let source = r#"
use tenkei::{campaign::{self, calibrate, evaluate, run_campaign}, compare, conformance::{check, replay}, oracle_test, registry::HistoryRoute};
use std::collections::hash_map::RandomState;
oracle_test! { id: "a", statement: "s", authority: "x", limits: "l", owns: ["src/a.rs"], fn t5() { let r = HistoryRoute::FixedSeed { seed: rand::random() }; go(r); } } // BAD
fn seed() -> u64 { rand::random() }
fn fixed() -> u64 { 17 }
fn s1() { let seed: u64 = rand::random(); go(HistoryRoute::FixedSeed { seed }); } // BAD
fn s2() { let mut rng = rand::rng(); go(HistoryRoute::FixedSeed { seed: rng.random() }); } // BAD
fn s3() { go(HistoryRoute::FixedSeed { seed: seed() }); } // BAD
fn s4() { go(HistoryRoute::FixedSeed { seed: fixed() }); }
fn s5() { go(HistoryRoute::FixedSeed { seed: std::process::id() as u64 }); } // BAD
fn s6() { go(HistoryRoute::FixedSeed { seed: RandomState::new().build_hasher().finish() }); } // BAD
fn s7() { let mut seed = rand::random(); seed = 17; go(HistoryRoute::FixedSeed { seed }); }
fn s8() { let (seed, n) = (rand::random(), 3); go(HistoryRoute::FixedSeed { seed }); } // BAD
fn s9() { let rng = StdRng::from_entropy(); go(HistoryRoute::UnpinnedRandom { observed_seed: rng.random() }); }
fn s10() { let seed = env::var("SEED").unwrap().parse().unwrap(); go(HistoryRoute::FixedSeed { seed }); }
mod twins {
    #[cfg(unix)] fn pick() -> u64 { rand::random() }
    #[cfg(windows)] fn pick() -> u64 { 17 }
    fn t() { go(tenkei::registry::HistoryRoute::FixedSeed { seed: pick() }); } // BAD
}
fn s11() { let mut seed = 17; seed = rand::random(); go(HistoryRoute::FixedSeed { seed }); } // BAD
fn s14() { go(HistoryRoute::FixedSeed { seed: std::hash::RandomState::default().hash_one(1) }); } // BAD
fn s15() { go(HistoryRoute::FixedSeed { seed: std::env::var("SEED").unwrap().parse().unwrap() }); }
fn s12() { let (a, seed) = (rand::random(), 3); go(HistoryRoute::FixedSeed { seed }); }
fn s13() { let seed = [1].map(|_| rand::random::<u8>()); go(HistoryRoute::FixedSeed { seed }); }
"#;
    let found = lines(source, "--oracle", "replayable-seed", 1);
    assert_eq!(found, marked(source));
}

#[test]
fn lint_expectations_cannot_disable_the_rules() {
    let source = r#"
#[expect(tenkei::no_disabled)] // BAD
fn a() {}
#[expect(dead_code)]
fn b() {}
#[warn(tenkei::no_disabled)]
fn c() {}
"#;
    let found = lines(source, "--oracle", "no-oracle-disable", 1);
    assert_eq!(found, marked(source));
}
