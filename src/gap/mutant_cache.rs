use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs, io,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tenkei::evidence::RoutedLawEvidence;

use super::{
    Baseline, Finding, Mutant, MutantStatus, Options, Report, Status,
    cache::{frame, hash_path, input_digest, publish},
    mutants_command, print_report, read_json, run_fresh,
};

type Failure = Box<dyn Error>;

#[derive(Default, Serialize)]
pub(super) struct Stats {
    hits: usize,
    misses: usize,
    executed: usize,
    reused: usize,
    quarantined: usize,
    audit_percentage: u8,
    audit_seed: u64,
    audits: Vec<Audit>,
}

#[derive(Serialize)]
struct Audit {
    mutant: Mutant,
    outcome: AuditOutcome,
    cached_report_dir: PathBuf,
    audit_report_dir: PathBuf,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum AuditOutcome {
    Matched,
    Mismatch,
    Inconclusive,
}

#[derive(Deserialize, Serialize)]
struct Record {
    finding: Finding,
    baseline_log_path: PathBuf,
    baseline_routed_evidence: Option<BTreeSet<RoutedLawEvidence>>,
    runner_version: String,
    digest: String,
}

struct Cache {
    root: PathBuf,
    fingerprint: String,
    shared: BTreeMap<(PathBuf, PathBuf), String>,
}

impl Cache {
    fn open(options: &Options) -> Result<Self, Failure> {
        let fingerprint = input_digest(options)?;
        let root = options
            .cache
            .as_ref()
            .unwrap()
            .join("mutants-v1")
            .join(&fingerprint);
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            fingerprint,
            shared: BTreeMap::new(),
        })
    }

    fn entry(&self, mutant: &Mutant) -> Result<PathBuf, Failure> {
        let mut key = Sha256::new();
        frame(&mut key, &serde_json::to_vec(mutant)?);
        Ok(self.root.join(format!("{:x}.json", key.finalize())))
    }

    fn quarantined(entry: &Path) -> io::Result<bool> {
        match fs::symlink_metadata(entry.with_extension("quarantine")) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn digest(&mut self, record: &Record) -> Result<String, Failure> {
        let finding = &record.finding;
        let dir = finding
            .report_dir
            .as_deref()
            .ok_or("missing mutant report directory")?;
        if !dir.is_absolute() || dir.file_name().is_none_or(|name| name != "mutants.out") {
            return Err("invalid mutant report directory".into());
        }
        let shared_key = (dir.to_owned(), record.baseline_log_path.clone());
        let shared = match self.shared.get(&shared_key) {
            Some(shared) => shared,
            None => {
                let mut digest = Sha256::new();
                for path in [
                    Path::new("mutants.json"),
                    Path::new("outcomes.json"),
                    &record.baseline_log_path,
                ] {
                    hash_artifact(&mut digest, dir, path)?;
                }
                let digest = format!("{:x}", digest.finalize());
                self.shared.entry(shared_key).or_insert(digest)
            }
        };
        let mut digest = Sha256::new();
        frame(&mut digest, self.fingerprint.as_bytes());
        frame(&mut digest, shared.as_bytes());
        frame(&mut digest, record.runner_version.as_bytes());
        frame(
            &mut digest,
            &serde_json::to_vec(&record.baseline_routed_evidence)?,
        );
        frame(&mut digest, &serde_json::to_vec(finding)?);
        hash_artifact(&mut digest, dir, &finding.log_path)?;
        let diff = finding.diff_path.as_deref().ok_or("missing mutant diff")?;
        hash_artifact(&mut digest, dir, diff)?;
        Ok(format!("{:x}", digest.finalize()))
    }

    fn load(&mut self, mutant: &Mutant, entry: &Path) -> Option<Record> {
        let record: Record = read_json(entry).ok()?;
        (&record.finding.mutant == mutant
            && reusable(&record.finding.status)
            && self.digest(&record).ok()? == record.digest
            && !Self::quarantined(entry).ok()?)
        .then_some(record)
    }
}

fn hash_artifact(digest: &mut Sha256, dir: &Path, relative: &Path) -> Result<(), Failure> {
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("invalid relative cargo-mutants artifact path".into());
    }
    let root = dir.canonicalize()?;
    let path = dir.join(relative).canonicalize()?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("cargo-mutants artifact is missing or escapes its report directory".into());
    }
    hash_path(digest, &path)
}

fn reusable(status: &MutantStatus) -> bool {
    matches!(status, MutantStatus::Caught | MutantStatus::Survived)
}

fn discover(options: &Options) -> Result<BTreeSet<Mutant>, Failure> {
    let output = mutants_command(options)
        .args(["--list", "--json"])
        .args(options.files.iter().map(|file| format!("--file={file}")))
        .stderr(std::process::Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(format!("cargo mutants discovery failed: {}", output.status).into());
    }
    let mutants: Vec<Mutant> = serde_json::from_slice(&output.stdout)?;
    let mut names = BTreeSet::new();
    for mutant in &mutants {
        if !options.files.contains(&mutant.file) {
            return Err("cargo mutants discovered a file outside the declared ownership".into());
        }
        if mutant.name.is_empty() || !names.insert(&mutant.name) {
            return Err(
                "cargo mutants discovery returned an empty or duplicate mutant name".into(),
            );
        }
    }
    Ok(mutants.into_iter().collect())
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

fn sampled<T>(
    hits: &BTreeMap<Mutant, T>,
    percent: u8,
    seed: u64,
) -> Result<BTreeSet<Mutant>, Failure> {
    let count = (hits.len() as u128 * u128::from(percent)).div_ceil(100) as usize;
    if count == 0 {
        return Ok(BTreeSet::new());
    }
    let mut ranked = Vec::with_capacity(hits.len());
    for mutant in hits.keys() {
        let mut rank = Sha256::new();
        frame(&mut rank, &seed.to_le_bytes());
        frame(&mut rank, &serde_json::to_vec(mutant)?);
        ranked.push((rank.finalize(), mutant));
    }
    ranked.sort_unstable();
    Ok(ranked
        .into_iter()
        .take(count)
        .map(|(_, mutant)| mutant.clone())
        .collect())
}

pub(super) fn run(options: &Options) -> Result<i32, Failure> {
    let mut cache = Cache::open(options)?;
    let discovered = discover(options)?;
    fs::create_dir(&options.output).map_err(|error| {
        format!(
            "create fresh gap output directory {}: {error}",
            options.output.display()
        )
    })?;
    let output = options.output.canonicalize()?;
    let mut hits = BTreeMap::new();
    let mut pending = BTreeSet::new();
    let mut stats = Stats {
        audit_percentage: options.audit_sample,
        audit_seed: options.audit_seed,
        ..Stats::default()
    };
    for mutant in &discovered {
        let entry = cache.entry(mutant)?;
        if Cache::quarantined(&entry)? {
            stats.quarantined += 1;
        } else if let Some(record) = cache.load(mutant, &entry) {
            hits.insert(mutant.clone(), record);
            continue;
        }
        pending.insert(mutant.clone());
    }
    stats.hits = hits.len();
    stats.misses = pending.len();
    pending.extend(sampled(&hits, options.audit_sample, options.audit_seed)?);

    let mut report = if pending.is_empty() {
        Report::empty(output.clone(), options.law.clone())
    } else {
        let filters = if pending == discovered {
            Vec::new()
        } else {
            pending
                .iter()
                .map(|mutant| exact_name_filter(&mutant.name))
                .collect()
        };
        let mut report = run_fresh(options, &output, &filters)?;
        let mut planned: Vec<Mutant> = read_json(&report.report_dir.join("mutants.json"))?;
        planned.sort_unstable();
        if !planned.iter().eq(&pending) {
            return Err(
                "cargo mutants planned a different set than the selected misses and audits".into(),
            );
        }
        report.baseline_report_dir = Some(report.report_dir.clone());
        report
    };
    if input_digest(options)? != cache.fingerprint {
        return Err(
            "gap inputs changed during execution; cached mutant evidence was preserved".into(),
        );
    }
    report.planned_mutants = discovered.len();
    if report.status == Status::BaselineFailed {
        return finish(report, stats, &output, options);
    }

    stats.executed = report.findings.len();
    for finding in &mut report.findings {
        finding.report_dir = Some(report.report_dir.clone());
    }
    record_fresh(&mut cache, &report, &mut hits, &mut stats)?;
    for (mutant, record) in hits {
        if Cache::quarantined(&cache.entry(&mutant)?)? {
            return Err("a selected mutant was quarantined during reuse; run gap again".into());
        }
        report.baseline = Some(Baseline::Passed);
        if report.baseline_report_dir.is_none() {
            report.baseline_routed_evidence = record.baseline_routed_evidence;
        } else if let (Some(combined), Some(evidence)) = (
            &mut report.baseline_routed_evidence,
            record.baseline_routed_evidence,
        ) {
            combined.extend(evidence);
        } else {
            report.baseline_routed_evidence = None;
        }
        report
            .baseline_report_dir
            .get_or_insert_with(|| record.finding.report_dir.clone().unwrap());
        report
            .cargo_mutants_version
            .get_or_insert(record.runner_version);
        report.findings.push(record.finding);
        stats.reused += 1;
    }
    report
        .findings
        .sort_unstable_by(|a, b| a.mutant.cmp(&b.mutant));
    if !report
        .findings
        .iter()
        .map(|finding| &finding.mutant)
        .eq(&discovered)
    {
        return Err("gap findings do not cover the discovered mutants".into());
    }
    report.classify();
    finish(report, stats, &output, options)
}

fn record_fresh(
    cache: &mut Cache,
    report: &Report,
    hits: &mut BTreeMap<Mutant, Record>,
    stats: &mut Stats,
) -> Result<(), Failure> {
    for finding in &report.findings {
        let entry = cache.entry(&finding.mutant)?;
        let eligible = reusable(&finding.status);
        let mut fresh = Record {
            finding: finding.clone(),
            baseline_log_path: report
                .baseline_log_path
                .clone()
                .ok_or("missing fresh baseline log")?,
            baseline_routed_evidence: report.baseline_routed_evidence.clone(),
            runner_version: report
                .cargo_mutants_version
                .clone()
                .ok_or("missing cargo-mutants version")?,
            digest: String::new(),
        };
        if eligible {
            fresh.digest = cache.digest(&fresh)?;
        }
        if let Some(previous) = hits.remove(&finding.mutant) {
            let outcome = if !eligible {
                AuditOutcome::Inconclusive
            } else if previous.finding.status == finding.status
                && previous.finding.evidence == finding.evidence
                && previous.finding.routed_evidence == finding.routed_evidence
                && previous.baseline_routed_evidence == fresh.baseline_routed_evidence
                && previous.runner_version == fresh.runner_version
            {
                AuditOutcome::Matched
            } else {
                AuditOutcome::Mismatch
            };
            let audit = Audit {
                mutant: finding.mutant.clone(),
                outcome,
                cached_report_dir: previous.finding.report_dir.unwrap(),
                audit_report_dir: report.report_dir.clone(),
            };
            if audit.outcome == AuditOutcome::Mismatch {
                publish(&entry.with_extension("quarantine"), &audit)?;
            }
            stats.audits.push(audit);
        } else if eligible && !Cache::quarantined(&entry)? {
            publish(&entry, &fresh)?;
        }
    }
    Ok(())
}

fn finish(
    mut report: Report,
    stats: Stats,
    output: &Path,
    options: &Options,
) -> Result<i32, Failure> {
    let audit_failed = stats
        .audits
        .iter()
        .any(|audit| audit.outcome != AuditOutcome::Matched);
    report.mutant_cache = Some(stats);
    report.apply_route_policy(options);
    publish(&output.join("report.json"), &report)?;
    let result = print_report(report)?;
    Ok(if audit_failed { 2 } else { result })
}
