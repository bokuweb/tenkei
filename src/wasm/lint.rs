//! The rules of `tenkei lint` for oracle files and production probes. They report what the
//! recommended rules of `@tanstack/eslint-plugin-oracles` report. The `owns` and `law-block`
//! rules are in `gaps::declarations`.

mod ambient;
mod campaigns;
mod directives;
mod disabled;
mod frameworks;
mod probes;
mod session;
mod sources;
mod syntax;
mod unit_tests;
mod values;
mod witness;

use std::{collections::BTreeMap, rc::Rc};

use oxc_allocator::Allocator;
use oxc_span::GetSpan;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

use super::gaps::line_of;
use session::{Project, Session};
use sources::{Sources, TestPackage};
use syntax::Module;
use values::Values;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    /// Whether the rules of oracle files apply.
    oracle: bool,
    /// Whether the rule of production probes applies.
    probes: bool,
    env_prefix: String,
    /// The modules that implement replay selection, by the end of their paths.
    implementation_modules: Vec<String>,
    /// The modules that write a replay witness, named in the same way.
    replay_witness_modules: Vec<String>,
    test_packages: BTreeMap<String, TestPackage>,
    non_test_packages: Vec<String>,
    unknown_sources: UnknownSources,
}

/// What an import is that no table and no setting classifies.
#[derive(Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum UnknownSources {
    #[default]
    Report,
    /// A test function, if it has the name of one.
    Test,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            oracle: false,
            probes: false,
            env_prefix: "ORACLE".into(),
            implementation_modules: Vec::new(),
            replay_witness_modules: Vec::new(),
            test_packages: BTreeMap::new(),
            non_test_packages: Vec::new(),
            unknown_sources: UnknownSources::Report,
        }
    }
}

/// Whether a path in `modules` is the end of `file`.
fn lists(modules: &[String], file: &str) -> bool {
    let file = file.replace('\\', "/");
    modules.iter().any(|module| {
        file.strip_suffix(module.as_str())
            .is_some_and(|directory| directory.is_empty() || directory.ends_with('/'))
    })
}

impl Settings {
    fn implements(&self, file: &str) -> bool {
        lists(&self.implementation_modules, file)
    }

    fn writes_witness(&self, file: &str) -> bool {
        lists(&self.replay_witness_modules, file)
    }
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Finding {
    line: usize,
    rule: &'static str,
    /// The name of the message in the ESLint plugin.
    id: &'static str,
    message: String,
}

struct Report<'a> {
    source: &'a str,
    findings: Vec<Finding>,
}

impl Report<'_> {
    fn add(
        &mut self,
        rule: &'static str,
        id: &'static str,
        at: impl GetSpan,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            line: line_of(self.source, at.span().start),
            rule,
            id,
            message: message.into(),
        });
    }
}

/// The findings in one file, as a JSON list in the order of their lines. `resolve` and
/// `read` give the project's other modules (see `session::Project`).
#[wasm_bindgen(js_name = lintOracleRules)]
pub fn lint_oracle_rules(
    file: &str,
    source: &str,
    settings: &str,
    resolve: &js_sys::Function,
    read: &js_sys::Function,
) -> Result<String, JsValue> {
    let run = || -> Result<Vec<Finding>, String> {
        let settings: Settings =
            serde_json::from_str(settings).map_err(|error| error.to_string())?;
        let allocator = Allocator::default();
        let sources = Sources::new(
            &allocator,
            &settings.test_packages,
            &settings.non_test_packages,
            settings.unknown_sources == UnknownSources::Test,
        )?;
        let module = Rc::new(Module::parse(&allocator, file, source)?);
        let session = Session::new(&allocator, Project { resolve, read }, sources);
        let mut report = Report {
            source,
            findings: Vec::new(),
        };
        directives::check(&module, &mut report);
        if settings.probes {
            probes::check(&module, &mut report);
        }
        if settings.oracle {
            let values = Values::new(module, &session);
            disabled::check(&values, &settings, &mut report);
            unit_tests::check(&values, &mut report);
            campaigns::check(&values, &settings, &mut report);
            ambient::check_parts(&values.module, &mut report);
            ambient::check_seeds(&values.module, &settings, &mut report);
        }
        report.findings.sort();
        report.findings.dedup();
        Ok(report.findings)
    };
    let findings = run().map_err(|error| JsValue::from_str(&error))?;
    serde_json::to_string(&findings).map_err(|error| JsValue::from_str(&error.to_string()))
}
