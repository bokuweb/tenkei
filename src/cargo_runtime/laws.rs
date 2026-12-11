use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use tenkei::mutation::{AggregateWork, RuntimeRouteWork};

use super::{
    ArchivedWorkspace, Failure, InstrumentedBuild, Options, Provenance, authored,
    build::{self, Kind, Target},
    runtime_gap, save_json, selection,
};
use crate::{
    gap::{RuntimeLaw, runtime_laws},
    runtime_gap::{MeasuredMutant, PreparedCargo, Verdict},
};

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
    mutations: Vec<MutationResult>,
}

#[derive(Serialize)]
struct MutationResult {
    site: String,
    exit_code: u8,
    work: WorkReport,
}

#[derive(Serialize)]
struct WorkReport {
    limit: u128,
    observed: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    cut_at: Option<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    routes: Vec<RuntimeRouteWork>,
}

struct PreparedLaw<'a> {
    law: &'a RuntimeLaw,
    registration: PathBuf,
    directory: PathBuf,
    candidates: Vec<String>,
    sites: Vec<String>,
    runtime: Option<PreparedCargo>,
}

impl<'a> PreparedLaw<'a> {
    fn finish(self) -> Result<LawResult<'a>, Failure> {
        let outcome = if let Some(runtime) = self.runtime {
            LawOutcome::Checked {
                directory: self.directory,
                exit_code: runtime.finish()?,
            }
        } else {
            LawOutcome::NoCandidates
        };
        Ok(LawResult {
            law: &self.law.id,
            registration: self.registration,
            test: &self.law.test,
            target: self.law.target.as_deref(),
            candidates: self.candidates,
            sites: self.sites,
            outcome,
        })
    }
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
    let mut laws = Vec::new();
    for (index, ((member, test_target), target_laws)) in by_target.into_iter().enumerate() {
        let target = Target {
            package: member,
            kind: test_target.map_or(Kind::LibTest, Kind::IntegrationTest),
            features: &options.features,
            all_features: options.all_features,
            no_default_features: options.no_default_features,
        };
        let directory = PathBuf::from(format!("target-{}", index + 1));
        laws.extend(prepare_target(
            archived,
            prefix,
            &directory,
            &target,
            &target_laws,
            options,
        )?);
    }
    let mutations = run_mutations(archived, &mut laws)?;
    let exit_code = laws
        .iter()
        .filter_map(|law| law.runtime.as_ref().map(PreparedCargo::baseline_exit))
        .chain(mutations.iter().map(|mutation| mutation.exit_code))
        .max()
        .unwrap_or(2);
    let results = laws
        .into_iter()
        .map(PreparedLaw::finish)
        .collect::<Result<_, _>>()?;
    let report = Report {
        revision: archived.revision,
        package,
        exit_code,
        laws: results,
        mutations,
    };
    save_json(&archived.output.join("laws.json"), &report)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit_code)
}

fn prepare_target<'a>(
    archived: &ArchivedWorkspace<'_>,
    prefix: &Path,
    directory: &Path,
    target: &Target<'_>,
    laws: &[&'a RuntimeLaw],
    options: &Options<'_>,
) -> Result<Vec<PreparedLaw<'a>>, Failure> {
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
            let location = directory.join(format!("law-{}", index + 1));
            let runtime = match instrumented.as_ref().filter(|_| !sites.is_empty()) {
                Some((built, _)) => {
                    let logs = archived.output.join(&location);
                    fs::create_dir(&logs)?;
                    Some(runtime_gap::prepare_cargo(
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
                        || execution_checkout(archived),
                    )?)
                }
                None => None,
            };
            Ok(PreparedLaw {
                law,
                registration: prefix.join(&law.file),
                directory: location,
                candidates,
                sites,
                runtime,
            })
        })
        .collect()
}

fn execution_checkout(archived: &ArchivedWorkspace<'_>) -> Result<tempfile::TempDir, Failure> {
    let execution = tempfile::tempdir_in(archived.scratch)?;
    authored::unpack(archived.archive, execution.path())?;
    Ok(execution)
}

fn run_mutations(
    archived: &ArchivedWorkspace<'_>,
    laws: &mut [PreparedLaw<'_>],
) -> Result<Vec<MutationResult>, Failure> {
    let mut owner_maxima: BTreeMap<PathBuf, u128> = BTreeMap::new();
    let mut scheduled: BTreeMap<String, BTreeMap<PathBuf, Vec<usize>>> = BTreeMap::new();
    for (index, law) in laws.iter().enumerate() {
        let Some(runtime) = &law.runtime else {
            continue;
        };
        let maximum = owner_maxima.entry(law.registration.clone()).or_default();
        *maximum = (*maximum).max(runtime.clean_call_max());
        for site in &law.sites {
            let owner = scheduled
                .entry(site.clone())
                .or_default()
                .entry(law.registration.clone())
                .or_default();
            if runtime.baseline_exit() == 0 {
                owner.push(index);
            }
        }
    }
    scheduled
        .into_iter()
        .filter(|(_, owners)| owners.values().any(|members| !members.is_empty()))
        .map(|(site, mut owners)| {
            for members in owners.values_mut() {
                members.sort_by_key(|&index| {
                    (
                        &laws[index].law.test,
                        &laws[index].law.id,
                        laws[index].law.target.as_deref(),
                    )
                });
            }
            let budget =
                AggregateWork::from_owner_maxima(owners.keys().map(|owner| owner_maxima[owner]));
            run_mutation(archived, laws, site, owners, &owner_maxima, budget)
        })
        .collect()
}

fn run_mutation(
    archived: &ArchivedWorkspace<'_>,
    laws: &mut [PreparedLaw<'_>],
    site: String,
    owners: BTreeMap<PathBuf, Vec<usize>>,
    owner_maxima: &BTreeMap<PathBuf, u128>,
    mut budget: AggregateWork,
) -> Result<MutationResult, Failure> {
    let mut exit_code = Verdict::Survived.exit();
    let mut cut_at = None;
    let mut routes = Vec::new();
    let mut infected = false;
    for (file, members) in owners {
        let file_maximum = owner_maxima[&file];
        let mut measured: Vec<(usize, MeasuredMutant)> = Vec::new();
        let mut stop_after_file = false;
        let mut timed_out = false;
        for index in members {
            let runtime = laws[index]
                .runtime
                .as_mut()
                .expect("scheduled law has a baseline");
            let result = runtime
                .execute_mutant(&site, Some(file_maximum), || execution_checkout(archived))?;
            timed_out = result.outcome() == Verdict::Timeout;
            stop_after_file = result.is_credited_call_cut()
                || result.is_progress_cut()
                || result.is_behavior_catch()
                || timed_out;
            let stop_in_file = stop_after_file || result.is_unjudged_call_cut();
            measured.push((index, result));
            if stop_in_file {
                break;
            }
        }
        if !timed_out {
            let calls = measured
                .iter()
                .flat_map(|(_, result)| result.counted_work())
                .fold(0u128, |total, route| {
                    total.saturating_add(u128::from(route.calls))
                });
            infected |= measured.iter().any(|(_, result)| result.infected_work());
            if budget.charge(calls) {
                cut_at = Some(file);
                for (index, mut result) in measured {
                    routes.extend_from_slice(result.counted_work());
                    if infected && !result.counted_work().is_empty() {
                        result.mark_aggregate_cut(budget.limit(), budget.counted());
                    } else {
                        result.discard_ordinary_verdict();
                    }
                    laws[index]
                        .runtime
                        .as_mut()
                        .expect("scheduled law")
                        .record(result);
                }
                exit_code = if infected {
                    Verdict::Caught
                } else {
                    Verdict::UnattributedFailure
                }
                .exit();
                break;
            }
        }
        let mut caught = false;
        for (index, result) in measured {
            caught |= result.outcome() == Verdict::Caught;
            exit_code = exit_code.max(result.outcome().exit());
            laws[index]
                .runtime
                .as_mut()
                .expect("scheduled law")
                .record(result);
        }
        if caught {
            exit_code = Verdict::Caught.exit();
        }
        if caught || stop_after_file {
            break;
        }
    }
    Ok(MutationResult {
        site,
        exit_code,
        work: WorkReport {
            limit: budget.limit(),
            observed: budget.counted(),
            cut_at,
            routes,
        },
    })
}
