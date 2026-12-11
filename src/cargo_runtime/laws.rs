use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;

use super::{
    ArchivedWorkspace, Failure, InstrumentedBuild, Options, Provenance, authored,
    build::{self, Kind, Target},
    runtime_gap, save_json, selection,
};
use crate::gap::{RuntimeLaw, runtime_laws};

#[derive(Serialize)]
struct LawResult<'a> {
    law: &'a str,
    registration: PathBuf,
    test: &'a str,
    target: Option<&'a str>,
    candidates: Vec<String>,
    sites: Vec<String>,
    #[serde(flatten)]
    outcome: LawOutcome,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum LawOutcome {
    Checked { directory: PathBuf, exit_code: u8 },
    NoCandidates,
}

#[derive(Serialize)]
struct Report<'a> {
    revision: &'a str,
    package: &'a str,
    exit_code: u8,
    laws: Vec<LawResult<'a>>,
}

pub(super) fn run(
    options: &Options<'_>,
    package: &str,
    archived: &ArchivedWorkspace<'_>,
) -> Result<u8, Failure> {
    let (workspace, mut registered) = runtime_laws(
        &archived.original.join(archived.member),
        package,
        &options.features,
        options.all_features,
        options.no_default_features,
        options.law,
        options.build_timeout,
    )?;
    let prefix = workspace.strip_prefix(archived.original)?;
    registered.sort_by(|a, b| {
        (&a.target, &a.id, &a.file, &a.test).cmp(&(&b.target, &b.id, &b.file, &b.test))
    });
    let mut by_target: BTreeMap<(&str, Option<&str>), Vec<&RuntimeLaw>> = BTreeMap::new();
    for law in &registered {
        by_target
            .entry((&law.package, law.target.as_deref()))
            .or_default()
            .push(law);
    }
    let mut results = Vec::new();
    for (index, ((member, test_target), laws)) in by_target.into_iter().enumerate() {
        let target = Target {
            package: member,
            kind: test_target.map_or(Kind::LibTest, Kind::IntegrationTest),
            features: &options.features,
            all_features: options.all_features,
            no_default_features: options.no_default_features,
        };
        let directory = PathBuf::from(format!("target-{}", index + 1));
        results.extend(run_target(
            archived, prefix, &directory, &target, &laws, options,
        )?);
    }
    let exit_code = results
        .iter()
        .filter_map(|entry| match entry.outcome {
            LawOutcome::Checked { exit_code, .. } => Some(exit_code),
            LawOutcome::NoCandidates => None,
        })
        .max()
        .unwrap_or(2);
    let report = Report {
        revision: archived.revision,
        package,
        exit_code,
        laws: results,
    };
    save_json(&archived.output.join("laws.json"), &report)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit_code)
}

fn run_target<'a>(
    archived: &ArchivedWorkspace<'_>,
    prefix: &Path,
    directory: &Path,
    target: &Target<'_>,
    laws: &[&'a RuntimeLaw],
    options: &Options<'_>,
) -> Result<Vec<LawResult<'a>>, Failure> {
    let output = archived.output.join(directory);
    let scratch = archived.scratch.join(directory);
    fs::create_dir(&output)?;
    fs::create_dir(&scratch)?;
    let original_logs = output.join("original-build");
    fs::create_dir(&original_logs)?;
    let original = build::build(
        target,
        archived.original,
        &archived.original.join(archived.member),
        &scratch.join("original-target"),
        &original_logs,
        options.build_timeout,
    )?;
    save_json(
        &output.join("cargo.json"),
        &Provenance {
            revision: archived.revision,
            manifest: &original.package_directory.join("Cargo.toml"),
            package: target.package,
            target_kind: target.kind.cargo_kind(),
            target: target.kind.name().unwrap_or("lib"),
            features: target.features,
            all_features: target.all_features,
            no_default_features: target.no_default_features,
            sources: &original.sources,
        },
    )?;
    let selection::OwnedSelection {
        selection: candidates,
        per_law,
    } = selection::owned(archived.original, &original.sources, prefix, laws)?;
    let instrumented = if candidates.sites.is_empty() {
        None
    } else {
        let checkout = scratch.join("instrumented");
        authored::extract_at(None, archived.revision, archived.archive, &checkout)?;
        InstrumentedBuild {
            target,
            original: archived.original,
            checkout: &checkout,
            member: archived.member,
            output: &output,
            target_dir: &scratch.join("instrumented-target"),
            timeout: options.build_timeout,
            automatic: true,
        }
        .run(candidates)?
    };
    let declared_sites = if let Some((built, selection)) = &instrumented {
        if let Some(file) = selection
            .files
            .keys()
            .find(|file| !built.sources.contains(*file))
        {
            return Err(format!("instrumented Cargo build did not use {}", file.display()).into());
        }
        save_json(&output.join("sites.json"), &selection.sites)?;
        selection
            .sites
            .iter()
            .map(|site| site.site.clone())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let eligible: BTreeSet<_> = declared_sites.iter().map(String::as_str).collect();

    laws.iter()
        .zip(per_law)
        .enumerate()
        .map(|(index, (law, candidates))| {
            let sites: Vec<_> = candidates
                .iter()
                .filter(|id| eligible.contains(id.as_str()))
                .cloned()
                .collect();
            let outcome = match instrumented.as_ref().filter(|_| !sites.is_empty()) {
                Some((built, _)) => {
                    let location = directory.join(format!("law-{}", index + 1));
                    let logs = archived.output.join(&location);
                    fs::create_dir(&logs)?;
                    let exit_code = runtime_gap::run_cargo(
                        runtime_gap::CargoRun {
                            output: &logs,
                            original: &original.executable,
                            instrumented: &built.executable,
                            relative_directory: &original.package_directory,
                            args: &[],
                            sites: &sites,
                            timeout: options.timeout,
                            law: Some(runtime_gap::NamedLaw {
                                id: &law.id,
                                test: &law.test,
                            }),
                            declared_sites: Some(&declared_sites),
                        },
                        || {
                            let execution = tempfile::tempdir_in(&scratch)?;
                            authored::unpack(archived.archive, execution.path())?;
                            Ok(execution)
                        },
                    )?;
                    LawOutcome::Checked {
                        directory: location,
                        exit_code,
                    }
                }
                None => LawOutcome::NoCandidates,
            };
            Ok(LawResult {
                law: &law.id,
                registration: prefix.join(&law.file),
                test: &law.test,
                target: law.target.as_deref(),
                candidates,
                sites,
                outcome,
            })
        })
        .collect()
}
