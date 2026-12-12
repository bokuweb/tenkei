use super::{
    Evidence, NonApplication, Site, TestRun, Verdict, check_ownership, extract,
    observation::{CleanObservations, Diagnostic},
    prepare_replacement,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    error::Error,
    fs::{self, File},
    path::{Path, PathBuf},
};
use tenkei::registry::Registry;

#[derive(Deserialize)]
struct Entry {
    id: String,
    source: PathBuf,
    find: String,
    replace: String,
    intent: String,
    author: String,
}

impl Entry {
    fn validate(&self) -> Result<(), Box<dyn Error>> {
        for (field, blank) in [
            ("id", self.id.trim().is_empty()),
            ("source", self.source.as_os_str().is_empty()),
            ("find", self.find.is_empty()),
            ("replace", self.replace.is_empty()),
            ("intent", self.intent.trim().is_empty()),
            ("author", self.author.trim().is_empty()),
        ] {
            if blank {
                return Err(
                    format!("authored mutant {:?} needs a nonempty {field}", self.id).into(),
                );
            }
        }
        if self.find == self.replace {
            return Err(format!(
                "authored mutant {:?} has identical find and replace",
                self.id
            )
            .into());
        }
        Ok(())
    }
}

struct Item {
    catalog_file: String,
    entry: Entry,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Baseline {
    NotRun,
    Passed,
    Failed,
}

#[derive(Serialize)]
struct CatalogReport<'a> {
    law: &'a str,
    revision: &'a str,
    verdict: Verdict,
    baseline: Baseline,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline_logs: Option<&'static str>,
    mutants: Vec<MutantReport>,
}

#[derive(Serialize)]
struct MutantReport {
    id: String,
    source: PathBuf,
    intent: String,
    author: String,
    catalog_file: String,
    verdict: Verdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<Site>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<NonApplication>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logs: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation_diagnostic: Option<Diagnostic>,
    #[serde(flatten)]
    evidence: Evidence,
}

fn read_catalog(directory: &Path) -> Result<Vec<Item>, Box<dyn Error>> {
    let mut files = fs::read_dir(directory)?
        .filter_map(|entry| match entry {
            Ok(entry)
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json") =>
            {
                Some(Ok(entry))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    files.sort_unstable_by_key(|file| file.file_name());

    let mut items = Vec::new();
    let mut ids = BTreeSet::new();
    for file in files {
        let catalog_file = file
            .file_name()
            .into_string()
            .map_err(|_| "authored catalog filenames must be UTF-8")?;
        if !file.file_type()?.is_file() {
            return Err(
                format!("authored catalog entry {catalog_file:?} must be a regular file").into(),
            );
        }
        let value: serde_json::Value = serde_json::from_reader(File::open(file.path())?)
            .map_err(|error| format!("invalid authored catalog file {catalog_file:?}: {error}"))?;
        let entries = match value {
            serde_json::Value::Array(entries) => entries,
            entry => vec![entry],
        };
        for entry in entries {
            let entry: Entry = serde_json::from_value(entry).map_err(|error| {
                format!("invalid authored catalog entry in {catalog_file:?}: {error}")
            })?;
            entry.validate()?;
            if !ids.insert(entry.id.clone()) {
                return Err(format!("duplicate authored mutant id {:?}", entry.id).into());
            }
            items.push(Item {
                catalog_file: catalog_file.clone(),
                entry,
            });
        }
    }
    Ok(items)
}

fn catalog_rank(verdict: &Verdict) -> u8 {
    match verdict {
        Verdict::NoMutants | Verdict::Caught => 0,
        Verdict::DoesNotApply => 1,
        Verdict::Survived => 2,
        Verdict::UnattributedFailure => 3,
        Verdict::Timeout => 4,
        Verdict::BaselineFailed => 5,
    }
}

pub(super) fn run(
    directory: &Path,
    registry: &Registry,
    scratch: &Path,
    revision: &str,
    output: &Path,
    runner: TestRun<'_>,
) -> Result<i32, Box<dyn Error>> {
    registry.get(runner.law)?;
    let items = read_catalog(directory)?;
    for item in &items {
        check_ownership(
            registry,
            runner.law,
            std::slice::from_ref(&item.entry.source),
        )?;
    }
    let archive = scratch.join("source.tar");
    let clean = scratch.join("baseline");
    extract(revision, &archive, &clean)?;
    let sites = items
        .iter()
        .map(|item| {
            let Entry {
                source,
                find,
                replace,
                ..
            } = &item.entry;
            Ok(prepare_replacement(&clean, source, find, replace)?
                .map(|replacement| replacement.site))
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;

    fs::create_dir(output)?;
    let baseline = if !sites.iter().any(Result::is_ok) {
        Baseline::NotRun
    } else if runner.baseline_passes(&clean, &output.join("baseline"))? {
        fs::create_dir(output.join("mutants"))?;
        Baseline::Passed
    } else {
        Baseline::Failed
    };
    let observations = if matches!(baseline, Baseline::Passed) {
        CleanObservations::repeat_baseline(&runner, scratch, &archive, revision, output)
    } else {
        None
    };
    let mut mutants = Vec::with_capacity(items.len());
    for (index, (item, site)) in items.into_iter().zip(sites).enumerate() {
        let Item {
            catalog_file,
            entry,
        } = item;
        let mut report = MutantReport {
            id: entry.id,
            source: entry.source,
            intent: entry.intent,
            author: entry.author,
            catalog_file,
            verdict: Verdict::BaselineFailed,
            site: None,
            reason: None,
            logs: None,
            diagnostic: None,
            observation_diagnostic: None,
            evidence: Evidence::default(),
        };
        match site {
            Err(reason) => {
                report.verdict = Verdict::DoesNotApply;
                report.reason = Some(reason);
            }
            Ok(site) => {
                report.site = Some(site);
                if matches!(baseline, Baseline::Passed) {
                    let name = format!("{:06}", index + 1);
                    let mutant = scratch.join(&name);
                    let logs = Path::new("mutants").join(name);
                    extract(revision, &archive, &mutant)?;
                    let replacement =
                        prepare_replacement(&mutant, &report.source, &entry.find, &entry.replace)?
                            .map_err(|_| {
                                format!(
                                    "archived source changed for authored mutant {:?}",
                                    report.id
                                )
                            })?;
                    fs::write(replacement.path, replacement.updated)?;
                    match runner.evaluate(&mutant, &output.join(&logs)) {
                        Ok((verdict, evidence)) => {
                            report.verdict = verdict;
                            report.evidence = evidence;
                            if let Some(observations) = &observations
                                && matches!(verdict, Verdict::Survived)
                            {
                                report.observation_diagnostic =
                                    Some(observations.compare(&output.join(&logs), runner.law));
                            }
                        }
                        Err(error) => {
                            report.verdict = Verdict::UnattributedFailure;
                            report.diagnostic = Some(error.to_string());
                        }
                    }
                    report.logs = Some(logs);
                    if let Err(error) = fs::remove_dir_all(mutant) {
                        let message =
                            format!("could not remove the temporary mutant checkout: {error}");
                        let diagnostic = report.diagnostic.get_or_insert_with(String::new);
                        if !diagnostic.is_empty() {
                            diagnostic.push('\n');
                        }
                        diagnostic.push_str(&message);
                    }
                }
            }
        }
        mutants.push(report);
    }
    let verdict = mutants
        .iter()
        .map(|mutant| mutant.verdict)
        .max_by_key(catalog_rank)
        .unwrap_or(Verdict::NoMutants);
    let report = CatalogReport {
        law: runner.law,
        revision,
        verdict,
        baseline_logs: (!matches!(baseline, Baseline::NotRun)).then_some("baseline"),
        baseline,
        mutants,
    };
    let summary = serde_json::to_string_pretty(&report)?;
    fs::write(output.join("report.json"), format!("{summary}\n"))?;
    println!("{summary}");
    Ok(verdict.exit())
}
