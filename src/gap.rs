mod cache;
mod cfg;
mod diff;
mod law_baseline;
mod law_discovery;
mod mutant_cache;
mod ownership;
mod rerun;
mod runtime_laws;
mod selection;

use std::{
    collections::BTreeSet,
    error::Error,
    fs,
    io::{self, BufRead},
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use cache::Cache;
use ownership::{Ownership, ResolvedOwnership};
pub(crate) use runtime_laws::{RuntimeLaw, runtime_laws};
use serde::{Deserialize, Serialize};
use tenkei::{
    config::Settings,
    evidence::{LawEvidence, RoutedLawEvidence, VIOLATION_PREFIX},
    registry::Registry,
};

#[derive(Default, Serialize)]
struct Timeouts {
    build_ms: Option<NonZeroU64>,
    test_ms: Option<NonZeroU64>,
}

impl Timeouts {
    fn apply(&self, command: &mut Command) {
        for (flag, milliseconds) in [
            ("--build-timeout", self.build_ms),
            ("--timeout", self.test_ms),
        ] {
            if let Some(milliseconds) = milliseconds {
                let ms = milliseconds.get();
                command.arg(format!("{flag}={}.{:03}", ms / 1000, ms % 1000));
            }
        }
    }
}

#[derive(Clone, Default, Deserialize, Eq, PartialEq, Serialize)]
struct CargoFeatures {
    names: BTreeSet<String>,
    all: bool,
    no_default: bool,
}

impl CargoFeatures {
    fn insert(&mut self, value: &str) -> Result<(), Box<dyn Error>> {
        let names: Vec<_> = value
            .split(|character: char| character == ',' || character.is_whitespace())
            .filter(|name| !name.is_empty())
            .collect();
        if names.is_empty() || names.iter().any(|name| name.starts_with('-')) {
            return Err(
                "--features expects comma-separated or space-separated Cargo feature names".into(),
            );
        }
        self.names.extend(names.into_iter().map(str::to_owned));
        Ok(())
    }

    fn apply(&self, command: &mut Command) {
        if !self.names.is_empty() {
            let names = self
                .names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(",");
            command.arg(format!("--features={names}"));
        }
        if self.all {
            command.arg("--all-features");
        }
        if self.no_default {
            command.arg("--no-default-features");
        }
    }
}

#[derive(Serialize)]
struct CampaignSeed {
    name: String,
    value: Option<i64>,
}

impl CampaignSeed {
    fn parse(prefix: Option<&str>, value: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let settings = Settings::new(prefix.unwrap_or("ORACLE"), None, &[])?;
        let name = settings.variable_name("SEED");
        let value = settings
            .read(|key| {
                if key == name {
                    value.map(str::to_owned)
                } else {
                    None
                }
            })?
            .campaign_seed();
        Ok(Self { name, value })
    }

    fn apply(&self, command: &mut Command) {
        if let Some(value) = self.value {
            command.env(&self.name, value.to_string());
        }
    }
}

struct Options {
    output: PathBuf,
    ownership: Ownership,
    law: Option<String>,
    law_baseline: Option<law_baseline::Inputs>,
    cache: Option<PathBuf>,
    gaps_of: Option<PathBuf>,
    selection: selection::Options,
    campaign_seed: CampaignSeed,
    timeouts: Timeouts,
    features: CargoFeatures,
    package: Option<String>,
    cache_inputs: Vec<PathBuf>,
    audit_reuse: bool,
    require_reproducible: bool,
    mutant_cache: bool,
    audit_sample: u8,
    audit_seed: u64,
}

struct Resolution<'a> {
    package: Option<&'a str>,
    features: &'a CargoFeatures,
    campaign_seed: Option<&'a CampaignSeed>,
    directory: Option<&'a Path>,
    target_directory: Option<&'a Path>,
    probe_timeout: Option<std::time::Duration>,
}

impl Options {
    fn resolution(&self) -> Resolution<'_> {
        Resolution {
            package: self.package.as_deref(),
            features: &self.features,
            campaign_seed: Some(&self.campaign_seed),
            directory: None,
            target_directory: None,
            probe_timeout: None,
        }
    }

    fn parse(args: &[String]) -> Result<Self, Box<dyn Error>> {
        let mut output = None;
        let mut ownership = Ownership::default();
        let mut law = None;
        let mut manifest = None;
        let mut law_tests = None;
        let mut law_file = None;
        let mut test_name = None;
        let mut discover_laws = false;
        let mut cache = None;
        let mut gaps_of = None;
        let mut only = Vec::new();
        let mut sample = None;
        let mut sample_seed = None;
        let mut diff_base = None;
        let mut seed = None;
        let mut env_prefix = None;
        let mut timeouts = Timeouts::default();
        let mut features = CargoFeatures::default();
        let mut package = None;
        let mut cache_inputs = Vec::new();
        let mut audit_reuse = false;
        let mut require_reproducible = false;
        let mut cache_mode = None;
        let mut audit_sample = None;
        let mut audit_seed = None;
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            if flag == "--audit-reuse" && !audit_reuse {
                audit_reuse = true;
                continue;
            }
            if flag == "--require-reproducible" && !require_reproducible {
                require_reproducible = true;
                continue;
            }
            if flag == "--discover-laws" && !discover_laws {
                discover_laws = true;
                continue;
            }
            if flag == "--all-features" && !features.all {
                features.all = true;
                continue;
            }
            if flag == "--no-default-features" && !features.no_default {
                features.no_default = true;
                continue;
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--output" if output.is_none() && !value.is_empty() => {
                    output = Some(PathBuf::from(value));
                }
                "--manifest" if manifest.is_none() && !value.is_empty() => {
                    manifest = Some(PathBuf::from(value));
                }
                "--law-tests" if law_tests.is_none() && !value.is_empty() => {
                    law_tests = Some(PathBuf::from(value));
                }
                "--law-file" if law_file.is_none() && !value.is_empty() => {
                    law_file = Some(value.clone());
                }
                "--test-name" if test_name.is_none() && !value.is_empty() => {
                    test_name = Some(value.clone());
                }
                "--law" if law.is_none() && !value.is_empty() => {
                    law = Some(value.clone());
                }
                "--gaps-of" if gaps_of.is_none() && !value.is_empty() => {
                    gaps_of = Some(PathBuf::from(value));
                }
                "--only" if !value.trim().is_empty() => only.push(value.clone()),
                "--sample" if sample.is_none() => {
                    sample = Some(
                        value
                            .parse::<NonZeroUsize>()
                            .map_err(|_| "--sample expects a positive number per source file")?,
                    );
                }
                "--sample-seed" if sample_seed.is_none() => {
                    sample_seed = Some(
                        value
                            .parse::<u64>()
                            .map_err(|_| "--sample-seed expects an unsigned integer")?,
                    );
                }
                "--diff-base" if diff_base.is_none() && !value.trim().is_empty() => {
                    diff_base = Some(value.clone());
                }
                "--seed" if seed.is_none() => seed = Some(value.as_str()),
                "--env-prefix" if env_prefix.is_none() => env_prefix = Some(value.as_str()),
                "--build-timeout-ms" if timeouts.build_ms.is_none() => {
                    timeouts.build_ms = Some(value.parse().map_err(
                        |_| "--build-timeout-ms expects a positive integer in milliseconds",
                    )?);
                }
                "--test-timeout-ms" if timeouts.test_ms.is_none() => {
                    timeouts.test_ms = Some(value.parse().map_err(
                        |_| "--test-timeout-ms expects a positive integer in milliseconds",
                    )?);
                }
                "--features" => features.insert(value)?,
                "--package" if package.is_none() => {
                    if !value.starts_with(|character: char| {
                        character.is_ascii_alphanumeric() || character == '_'
                    }) || !value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                    {
                        return Err("--package expects an exact Cargo package name".into());
                    }
                    package = Some(value.clone());
                }
                "--cache" if cache.is_none() && !value.is_empty() => {
                    cache = Some(PathBuf::from(value));
                }
                "--cache-mode" if cache_mode.is_none() => match value.as_str() {
                    "whole" => cache_mode = Some(false),
                    "mutant" => cache_mode = Some(true),
                    _ => return Err("--cache-mode expects whole or mutant".into()),
                },
                "--audit-sample" if audit_sample.is_none() => {
                    audit_sample = Some(
                        value
                            .parse::<u8>()
                            .ok()
                            .filter(|p| *p <= 100)
                            .ok_or("--audit-sample expects an integer between 0 and 100")?,
                    );
                }
                "--audit-seed" if audit_seed.is_none() => {
                    audit_seed = Some(
                        value
                            .parse::<u64>()
                            .map_err(|_| "--audit-seed expects an unsigned integer")?,
                    );
                }
                "--cache-input" if !value.is_empty() => {
                    cache_inputs.push(PathBuf::from(value));
                }
                "--file" => ownership.insert_file(value)?,
                _ => return Err(format!("invalid gap option: {flag}").into()),
            }
        }
        let output = output.ok_or("gap requires --output <new-directory>")?;
        if !discover_laws && (law_file.is_some() || test_name.is_some()) {
            return Err("--law-file and --test-name require --discover-laws".into());
        }
        let law_baseline = match (&law, manifest, law_tests, discover_laws) {
            (None, Some(manifest), Some(bindings), false) if ownership.is_empty() => {
                Some(law_baseline::Inputs::Explicit { manifest, bindings })
            }
            (_, None, None, true) if ownership.is_empty() => {
                Some(law_baseline::Inputs::Discovered {
                    id: law.take(),
                    file: law_file,
                    test: test_name,
                })
            }
            (Some(id), Some(path), None, false) if ownership.is_empty() => {
                let registry: Registry = read_json(&path)?;
                for selector in &registry.get(id)?.owns {
                    ownership.insert_selector(selector)?;
                }
                None
            }
            (None, None, None, false) if !ownership.is_empty() => None,
            _ => {
                return Err(
                    "gap requires --file, --discover-laws, or --manifest with either --law or --law-tests".into(),
                );
            }
        };
        let selection = selection::Options::new(only, sample, sample_seed, diff_base)?;
        let campaign_seed = CampaignSeed::parse(env_prefix, seed)?;
        if gaps_of.is_some() || selection.is_active() {
            if law_baseline.is_some() {
                return Err(
                    "--gaps-of, --only, --sample and --diff-base support whole-run checks with --file or --manifest and --law"
                        .into(),
                );
            }
            if cache.is_some()
                || !cache_inputs.is_empty()
                || cache_mode.is_some()
                || audit_reuse
                || audit_sample.is_some()
                || audit_seed.is_some()
            {
                return Err(
                    "--gaps-of, --only, --sample and --diff-base run fresh and do not accept cache options"
                        .into(),
                );
            }
        }
        if law_baseline.is_some()
            && (cache.is_some()
                || !cache_inputs.is_empty()
                || cache_mode.is_some()
                || audit_reuse
                || audit_sample.is_some()
                || audit_seed.is_some())
        {
            return Err("per-law gap checks use fresh runs and do not accept cache options".into());
        }
        if require_reproducible && law.is_none() && law_baseline.is_none() {
            return Err(
                "--require-reproducible requires --discover-laws or --manifest with --law or --law-tests".into(),
            );
        }
        if cache.is_none() && (audit_reuse || !cache_inputs.is_empty()) {
            return Err("--audit-reuse and --cache-input require --cache".into());
        }
        let mutant_cache = cache_mode.unwrap_or(false);
        if cache_mode.is_some() && cache.is_none() {
            return Err("--cache-mode requires --cache".into());
        }
        if (audit_sample.is_some() || audit_seed.is_some()) && !mutant_cache {
            return Err("--audit-sample and --audit-seed require --cache-mode mutant".into());
        }
        if audit_reuse && audit_sample.is_some() {
            return Err("specify either --audit-reuse or --audit-sample".into());
        }
        if audit_seed.is_some() && audit_sample.is_none() {
            return Err("--audit-seed requires --audit-sample".into());
        }
        cache_inputs.sort_unstable();
        cache_inputs.dedup();
        Ok(Self {
            output,
            ownership,
            law,
            law_baseline,
            cache,
            gaps_of,
            selection,
            campaign_seed,
            timeouts,
            features,
            package,
            cache_inputs,
            audit_reuse,
            require_reproducible,
            mutant_cache,
            audit_sample: audit_sample.unwrap_or(if audit_reuse { 100 } else { 0 }),
            audit_seed: audit_seed.unwrap_or(0),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    line: usize,
    column: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    start: Position,
    end: Position,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Mutant {
    file: String,
    span: Span,
    package: String,
    name: String,
    replacement: String,
    genre: String,
}

#[derive(Deserialize)]
enum Scenario {
    Baseline,
    Mutant(Mutant),
}

#[derive(Deserialize)]
enum Summary {
    Success,
    Failure,
    CaughtMutant,
    MissedMutant,
    Timeout,
    Unviable,
}

#[derive(Deserialize)]
struct Outcome {
    scenario: Scenario,
    summary: Summary,
    log_path: PathBuf,
    diff_path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Lab {
    outcomes: Vec<Outcome>,
    cargo_mutants_version: String,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum MutantStatus {
    Caught,
    Survived,
    Unviable,
    Timeout,
}

#[derive(Clone, Deserialize, Serialize)]
struct Finding {
    mutant: Mutant,
    status: MutantStatus,
    evidence: Vec<LawEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    routed_evidence: Vec<RoutedLawEvidence>,
    log_path: PathBuf,
    diff_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report_dir: Option<PathBuf>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Baseline {
    Passed,
    Failed,
    Timeout,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Passed,
    Gaps,
    Timeout,
    BaselineFailed,
    NoMutants,
    NoViableMutants,
}

impl Status {
    fn codes(&self) -> (i32, i32) {
        match self {
            Self::Passed => (0, 0),
            Self::Gaps => (2, 1),
            Self::Timeout => (3, 3),
            Self::BaselineFailed => (4, 4),
            Self::NoMutants | Self::NoViableMutants => (0, 5),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum CacheState {
    Miss,
    Hit,
    Audited,
    AuditMismatch,
    Quarantined,
}

#[derive(Serialize)]
struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_inventory: Option<selection::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rerun_of: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rerun_selection: Option<rerun::Selection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache: Option<CacheState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mutant_cache: Option<mutant_cache::Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cached_report_dir: Option<PathBuf>,
    law: Option<String>,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    runner_status: Option<Status>,
    baseline: Option<Baseline>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline_report_dir: Option<PathBuf>,
    #[serde(skip)]
    baseline_log_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline_routed_evidence: Option<BTreeSet<RoutedLawEvidence>>,
    planned_mutants: usize,
    findings: Vec<Finding>,
    cargo_mutants_version: Option<String>,
    report_dir: PathBuf,
}

impl Report {
    fn empty(report_dir: PathBuf, law: Option<String>) -> Self {
        Self {
            candidate_inventory: None,
            rerun_of: None,
            rerun_selection: None,
            cache: None,
            mutant_cache: None,
            cached_report_dir: None,
            law,
            status: Status::NoMutants,
            runner_status: None,
            baseline: None,
            baseline_report_dir: None,
            baseline_log_path: None,
            baseline_routed_evidence: None,
            planned_mutants: 0,
            findings: Vec::new(),
            cargo_mutants_version: None,
            report_dir,
        }
    }

    fn cacheable(&self) -> bool {
        matches!(self.status, Status::Passed | Status::Gaps)
    }

    fn equivalent_outcomes(&self, other: &Self) -> bool {
        self.law == other.law
            && self.status == other.status
            && self.baseline == other.baseline
            && self.baseline_routed_evidence == other.baseline_routed_evidence
            && self.planned_mutants == other.planned_mutants
            && self.cargo_mutants_version == other.cargo_mutants_version
            && self
                .findings
                .iter()
                .map(|f| (&f.mutant, &f.status, &f.evidence, &f.routed_evidence))
                .eq(other
                    .findings
                    .iter()
                    .map(|f| (&f.mutant, &f.status, &f.evidence, &f.routed_evidence)))
    }

    fn read(
        report_dir: PathBuf,
        ownership: &ResolvedOwnership,
        law: Option<String>,
        expected: Option<&BTreeSet<Mutant>>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut planned: Vec<Mutant> = read_json(&report_dir.join("mutants.json"))?;
        planned.sort_unstable();
        if expected.is_some_and(|expected| !planned.iter().eq(expected)) {
            return Err("cargo mutants planned a different set than the selected ownership, misses, or audits".into());
        }
        if planned.iter().any(|mutant| !ownership.owns(mutant)) {
            return Err("cargo-mutants selected a mutant outside the declared ownership".into());
        }
        let mut report = Self::empty(report_dir, law);
        report.planned_mutants = planned.len();
        if planned.is_empty() {
            return Ok(report);
        }
        let lab: Lab = read_json(&report.report_dir.join("outcomes.json"))?;
        report.cargo_mutants_version = Some(lab.cargo_mutants_version);
        for outcome in lab.outcomes {
            match outcome.scenario {
                Scenario::Baseline => {
                    if report.baseline.is_some() {
                        return Err("cargo-mutants returned multiple baseline outcomes".into());
                    }
                    if matches!(outcome.summary, Summary::Success) {
                        report.baseline_routed_evidence =
                            law_evidence(&report.report_dir, &outcome.log_path)?
                                .map(|log| log.routed);
                    }
                    report.baseline_log_path = Some(outcome.log_path);
                    report.baseline = Some(match outcome.summary {
                        Summary::Success => Baseline::Passed,
                        Summary::Failure => Baseline::Failed,
                        Summary::Timeout => Baseline::Timeout,
                        _ => {
                            return Err("cargo-mutants returned an invalid baseline outcome".into());
                        }
                    });
                }
                Scenario::Mutant(mutant) => {
                    let status = match outcome.summary {
                        Summary::CaughtMutant => MutantStatus::Caught,
                        Summary::MissedMutant => MutantStatus::Survived,
                        Summary::Unviable => MutantStatus::Unviable,
                        Summary::Timeout => MutantStatus::Timeout,
                        _ => {
                            return Err(
                                "cargo-mutants returned an unclassified mutant outcome".into()
                            );
                        }
                    };
                    let evidence = if status == MutantStatus::Caught {
                        law_evidence(&report.report_dir, &outcome.log_path)?.unwrap_or_default()
                    } else {
                        EvidenceLog::default()
                    };
                    report.findings.push(Finding {
                        mutant,
                        status,
                        evidence: evidence.legacy.into_iter().collect(),
                        routed_evidence: evidence.routed.into_iter().collect(),
                        log_path: outcome.log_path,
                        diff_path: outcome.diff_path,
                        report_dir: None,
                    });
                }
            }
        }
        report
            .findings
            .sort_unstable_by(|a, b| a.mutant.cmp(&b.mutant));
        let Some(baseline) = &report.baseline else {
            return Err("cargo-mutants did not report a baseline outcome".into());
        };
        if *baseline != Baseline::Passed {
            if !report.findings.is_empty() {
                return Err(
                    "cargo-mutants reported mutant outcomes after a failed baseline".into(),
                );
            }
            report.status = Status::BaselineFailed;
            return Ok(report);
        }

        if !planned
            .iter()
            .eq(report.findings.iter().map(|finding| &finding.mutant))
        {
            return Err("cargo-mutants outcomes do not cover the planned mutants".into());
        }
        report.classify();
        Ok(report)
    }

    fn apply_route_policy(&mut self, options: &Options) {
        if !options.require_reproducible {
            return;
        }

        self.runner_status = Some(self.status);
        let law = self
            .law
            .as_deref()
            .expect("reproducible mode selects a law");
        let counts = |evidence: &RoutedLawEvidence| evidence.supports_reproducible_detection(law);

        if self.baseline == Some(Baseline::Passed)
            && self
                .baseline_routed_evidence
                .as_ref()
                .is_none_or(|evidence| evidence.iter().any(counts))
        {
            self.status = Status::BaselineFailed;
        } else if self.status == Status::Passed
            && self.findings.iter().any(|finding| {
                finding.status == MutantStatus::Caught
                    && !finding.routed_evidence.iter().any(counts)
            })
        {
            self.status = Status::Gaps;
        }
    }

    fn classify(&mut self) {
        if self.planned_mutants == 0 {
            self.status = Status::NoMutants;
            return;
        }
        self.status = if self
            .findings
            .iter()
            .any(|finding| finding.status == MutantStatus::Timeout)
        {
            Status::Timeout
        } else if self
            .findings
            .iter()
            .any(|finding| finding.status == MutantStatus::Survived)
        {
            Status::Gaps
        } else if self
            .findings
            .iter()
            .any(|finding| finding.status == MutantStatus::Caught)
        {
            Status::Passed
        } else {
            Status::NoViableMutants
        };
    }
}

#[derive(Default)]
struct EvidenceLog {
    legacy: BTreeSet<LawEvidence>,
    routed: BTreeSet<RoutedLawEvidence>,
}

fn report_log(
    dir: &Path,
    relative: &Path,
) -> Result<Option<io::BufReader<fs::File>>, Box<dyn Error>> {
    use std::path::Component;

    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("cargo-mutants returned an invalid log path".into());
    }
    let path = match dir.join(relative).canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !path.starts_with(dir.canonicalize()?) {
        return Err("cargo-mutants log path escapes its report directory".into());
    }
    Ok(Some(io::BufReader::new(fs::File::open(path)?)))
}

fn law_evidence(dir: &Path, relative: &Path) -> Result<Option<EvidenceLog>, Box<dyn Error>> {
    let Some(reader) = report_log(dir, relative)? else {
        return Ok(None);
    };
    let mut evidence = EvidenceLog::default();
    for line in reader.lines() {
        let line = line?;
        if let Some(json) = line.trim().strip_prefix(VIOLATION_PREFIX) {
            let verdict: LawEvidence = serde_json::from_str(json)?;
            if verdict.law.trim().is_empty() || verdict.checkpoint.trim().is_empty() {
                return Err("oracle evidence needs a law and checkpoint".into());
            }
            evidence.legacy.insert(verdict);
        } else if let Some(verdict) = RoutedLawEvidence::parse_line(&line)? {
            evidence.routed.insert(verdict);
        }
    }
    Ok(Some(evidence))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, Box<dyn Error>> {
    let file = fs::File::open(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    serde_json::from_reader(io::BufReader::new(file))
        .map_err(|error| format!("parse {}: {error}", path.display()).into())
}

pub fn run(args: &[String]) -> Result<i32, Box<dyn Error>> {
    let options = Options::parse(args)?;
    if let Some(inputs) = &options.law_baseline {
        return law_baseline::run(&options, inputs);
    }
    let resolved = options.ownership.resolve(&options.resolution())?;
    if options.mutant_cache {
        return mutant_cache::run(&options, &resolved);
    }
    let sources = rerun::Sources::capture(&resolved);
    if options.gaps_of.is_some() || options.selection.is_active() {
        return rerun::run(&options, &resolved, &sources?);
    }
    let sources = sources.ok();
    let cache = Cache::open(&options, &resolved)?;
    let output = create_output(&options.output)?;
    let cached = cache
        .as_ref()
        .and_then(|cache| cache.load(&options, &resolved));
    let cached = match cached {
        Some(mut report) if !options.audit_reuse => {
            resolved.ensure_current()?;
            report.cache = Some(CacheState::Hit);
            return rerun::finish(&options, &output, report, sources.as_ref());
        }
        evidence => evidence,
    };

    let mut report = if options.ownership.is_scoped() {
        let discovered = discover(&options, &resolved)?;
        run_fresh(
            &options,
            &resolved,
            &output,
            Some(RunSelection {
                mutants: &discovered.owned,
                filter: discovered.excluded,
            }),
        )?
    } else {
        run_fresh(&options, &resolved, &output, None)?
    };
    resolved.ensure_current()?;
    if let Some(cache) = cache {
        match cached {
            Some(previous) => {
                if !cache.inputs_unchanged(&options, &resolved)? {
                    return Err(
                        "gap inputs changed during audit; cached evidence was preserved".into(),
                    );
                }
                let same = report.equivalent_outcomes(&previous);
                if !same {
                    cache.quarantine(&previous.report_dir, &report.report_dir)?;
                }
                report.cached_report_dir = Some(previous.report_dir);
                report.cache = Some(if same {
                    CacheState::Audited
                } else {
                    CacheState::AuditMismatch
                });
                if !same {
                    eprintln!(
                        "gap evidence audit found different outcomes; preserving the cached report"
                    );
                    report.apply_route_policy(&options);
                    print_report(report)?;
                    return Ok(2);
                }
            }
            None => {
                cache.store(&options, &resolved, &report)?;
                report.cache = Some(if cache.quarantined()? {
                    CacheState::Quarantined
                } else {
                    CacheState::Miss
                });
            }
        }
    }
    rerun::finish(&options, &output, report, sources.as_ref())
}

fn create_output(path: &Path) -> Result<PathBuf, Box<dyn Error>> {
    fs::create_dir(path).map_err(|error| {
        format!(
            "create fresh gap output directory {}: {error}",
            path.display()
        )
    })?;
    Ok(path.canonicalize()?)
}

fn print_report(report: Report) -> Result<i32, Box<dyn Error>> {
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(report.status.codes().1)
}

fn mutants_command(options: &Options) -> Command {
    let mut command = Command::new("cargo");
    command
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .args(["mutants", "--no-config"])
        .stdin(Stdio::null());
    options.features.apply(&mut command);
    options.campaign_seed.apply(&mut command);
    if let Some(package) = &options.package {
        command.arg(format!("--package={package}"));
    } else if options.mutant_cache {
        command.arg("--workspace");
    }
    command
}

struct Discovery {
    owned: BTreeSet<Mutant>,
    excluded: bool,
}

fn discover(options: &Options, resolved: &ResolvedOwnership) -> Result<Discovery, Box<dyn Error>> {
    let output = mutants_command(options)
        .args(["--list", "--json"])
        .args(resolved.files().map(|file| format!("--file={file}")))
        .stderr(std::process::Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(format!("cargo mutants discovery failed: {}", output.status).into());
    }
    let mutants: Vec<Mutant> = serde_json::from_slice(&output.stdout)?;
    let mut names = BTreeSet::new();
    for mutant in &mutants {
        if !resolved.contains_file(&mutant.file) {
            return Err("cargo mutants discovered a file outside the declared ownership".into());
        }
        if mutant.span.start.line == 0
            || mutant.span.start.column == 0
            || mutant.span.end.line == 0
            || mutant.span.end.column == 0
            || mutant.span.start > mutant.span.end
        {
            return Err("cargo mutants discovery returned an invalid source span".into());
        }
        if mutant.name.is_empty() || !names.insert(&mutant.name) {
            return Err(
                "cargo mutants discovery returned an empty or duplicate mutant name".into(),
            );
        }
    }
    let before = mutants.len();
    let owned: BTreeSet<_> = mutants
        .into_iter()
        .filter(|mutant| resolved.owns(mutant))
        .collect();
    resolved.ensure_current()?;
    Ok(Discovery {
        excluded: before != owned.len(),
        owned,
    })
}

fn exact_name_filter(name: &str) -> String {
    let mut filter = String::from("^");
    for ch in name.chars() {
        if "\\.+*?()|[]{}^$".contains(ch) {
            filter.push('\\');
        }
        filter.push(ch);
    }
    filter.push('$');
    filter
}

struct RunSelection<'a> {
    mutants: &'a BTreeSet<Mutant>,
    filter: bool,
}

fn run_fresh(
    options: &Options,
    resolved: &ResolvedOwnership,
    output: &Path,
    selection: Option<RunSelection<'_>>,
) -> Result<Report, Box<dyn Error>> {
    run_with_target(options, resolved, output, selection, None)
}

fn run_with_target(
    options: &Options,
    resolved: &ResolvedOwnership,
    output: &Path,
    selection: Option<RunSelection<'_>>,
    target: Option<&law_baseline::Binding>,
) -> Result<Report, Box<dyn Error>> {
    let law = target
        .map(|target| target.law.clone())
        .or_else(|| options.law.clone());
    if selection
        .as_ref()
        .is_some_and(|selection| selection.mutants.is_empty())
    {
        return Ok(Report::empty(output.to_owned(), law));
    }
    let mut cargo = mutants_command(options);
    options.timeouts.apply(&mut cargo);
    cargo
        // Keep baseline witnesses visible even when libtest reports success.
        // The same evidence supports either policy when the run is cached.
        .env("RUST_TEST_NOCAPTURE", "1")
        // Each worker builds in its own copy. A target directory shared through
        // a Cargo wrapper, environment or configuration would mix their binaries.
        .arg("--cargo-arg=--target-dir=target")
        .arg("--output")
        .arg(output)
        .args(resolved.files().map(|file| format!("--file={file}")))
        .stdin(Stdio::null())
        .stdout(Stdio::from(io::stderr()));
    if let Some(selection) = &selection
        && selection.filter
    {
        cargo.args(
            selection
                .mutants
                .iter()
                .map(|mutant| format!("--re={}", exact_name_filter(&mutant.name))),
        );
    }
    if let Some(target) = target {
        target.arguments(&mut cargo);
    }
    if let Some(package) = &options.package {
        cargo.arg(format!("--test-package={package}"));
    }
    if options.mutant_cache {
        // A partial run must keep the same baseline test scope as a full run.
        if options.package.is_none() {
            cargo.args(["--test-workspace=false", "--cargo-arg=--workspace"]);
        }
        cargo.arg("--cargo-arg=--locked");
    }
    let status = cargo
        .status()
        .map_err(|error| format!("start cargo mutants: {error}"))?;
    let Some(code @ (0 | 2 | 3 | 4)) = status.code() else {
        return Err(format!("cargo mutants failed to run: {status}").into());
    };
    let report = Report::read(
        output.join("mutants.out"),
        resolved,
        law,
        selection.map(|selection| selection.mutants),
    )?;
    let (expected, _) = report.status.codes();
    if code != expected {
        return Err(
            format!("cargo mutants exited with {code} but its report implies {expected}").into(),
        );
    }
    Ok(report)
}
