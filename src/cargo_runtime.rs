mod build;
mod diagnostics;
mod laws;
mod selection;

use std::{
    error::Error,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use serde::Serialize;

use crate::{authored, runtime_gap};
use build::{Kind, Target};

type Failure = Box<dyn Error>;

#[derive(Default)]
struct Options<'a> {
    package: Option<&'a str>,
    kind: Option<Kind<'a>>,
    manifest: Option<PathBuf>,
    output: Option<PathBuf>,
    plan: Option<PathBuf>,
    sources: Vec<PathBuf>,
    features: Vec<String>,
    all_features: bool,
    no_default_features: bool,
    list: bool,
    discover_laws: bool,
    law: Option<&'a str>,
    build_timeout: Option<Duration>,
    timeout: Option<Duration>,
    args: &'a [String],
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, Failure> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--" => {
                    options.args = args.as_slice();
                    break;
                }
                "--list" if !options.list => {
                    options.list = true;
                    continue;
                }
                "--discover-laws" if !options.discover_laws => {
                    options.discover_laws = true;
                    continue;
                }
                "--all-features" if !options.all_features => {
                    options.all_features = true;
                    continue;
                }
                "--no-default-features" if !options.no_default_features => {
                    options.no_default_features = true;
                    continue;
                }
                _ => {}
            }
            let value = || format!("cargo-runtime-gap {flag} requires a value");
            let value = args.next().ok_or_else(value)?;
            match flag.as_str() {
                "--package" if options.package.is_none() => options.package = Some(value),
                "--law" if options.law.is_none() => options.law = Some(value),
                "--bin" if options.kind.is_none() => options.kind = Some(Kind::Bin(value)),
                "--example" if options.kind.is_none() => options.kind = Some(Kind::Example(value)),
                "--manifest-path" if options.manifest.is_none() => {
                    options.manifest = Some(value.into())
                }
                "--output" if options.output.is_none() => options.output = Some(value.into()),
                "--plan" if options.plan.is_none() => options.plan = Some(value.into()),
                "--source" => options.sources.push(value.into()),
                "--features" => options.features.push(value.clone()),
                "--build-timeout-ms" if options.build_timeout.is_none() => {
                    options.build_timeout = Some(duration(value)?)
                }
                "--timeout-ms" if options.timeout.is_none() => {
                    options.timeout = Some(duration(value)?)
                }
                _ => {
                    return Err(format!(
                        "unexpected or repeated cargo-runtime-gap option {flag:?}"
                    )
                    .into());
                }
            }
        }
        let selected = u8::from(options.list)
            + u8::from(options.plan.is_some())
            + u8::from(!options.sources.is_empty())
            + u8::from(options.discover_laws);
        if selected != 1 {
            return Err(
                "cargo-runtime-gap requires one of --discover-laws, --list, --plan, or --source"
                    .into(),
            );
        }
        if options.law.is_some() && !options.discover_laws {
            return Err("cargo-runtime-gap --law requires --discover-laws".into());
        }
        if options.discover_laws && (options.kind.is_some() || !options.args.is_empty()) {
            return Err("cargo-runtime-gap --discover-laws selects the target and exact test arguments from each law".into());
        }
        if options.list && !options.args.is_empty() {
            return Err("cargo-runtime-gap --list does not run a test command".into());
        }
        Ok(options)
    }
}

fn duration(value: &str) -> Result<Duration, Failure> {
    let milliseconds = value.parse()?;
    if milliseconds == 0 {
        return Err("cargo-runtime-gap timeout must be positive".into());
    }
    Ok(Duration::from_millis(milliseconds))
}

fn command_line(command: &mut Command, operation: &str) -> Result<String, Failure> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!(
            "{operation}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    let text = String::from_utf8(output.stdout)?;
    Ok(text.trim_end_matches(['\r', '\n']).to_owned())
}

fn manifest_directory(manifest: Option<&Path>) -> Result<PathBuf, Failure> {
    let manifest = match manifest {
        Some(path) => path.to_owned(),
        None => command_line(
            Command::new("cargo").args(["locate-project", "--message-format", "plain"]),
            "locate Cargo manifest",
        )?
        .into(),
    };
    let manifest = manifest.canonicalize()?;
    if manifest.file_name() != Some("Cargo.toml".as_ref()) || !manifest.is_file() {
        return Err("cargo-runtime-gap requires a Cargo.toml manifest".into());
    }
    Ok(manifest
        .parent()
        .ok_or("Cargo manifest has no parent")?
        .to_owned())
}

fn git_value(root: &Path, flag: &str) -> Result<String, Failure> {
    command_line(
        Command::new("git")
            .current_dir(root)
            .args(["rev-parse", flag]),
        "resolve Git checkout",
    )
}

fn save_json<T: Serialize + ?Sized>(path: &Path, data: &T) -> Result<(), Failure> {
    let mut file = File::create_new(path)?;
    serde_json::to_writer_pretty(&mut file, data)?;
    writeln!(file)?;
    Ok(())
}

#[derive(Serialize)]
struct Provenance<'a> {
    revision: &'a str,
    manifest: &'a Path,
    package: &'a str,
    target_kind: &'a str,
    target: &'a str,
    features: &'a [String],
    all_features: bool,
    no_default_features: bool,
    sources: &'a std::collections::BTreeSet<PathBuf>,
}

struct InstrumentedBuild<'a> {
    target: &'a Target<'a>,
    original: &'a Path,
    checkout: &'a Path,
    member: &'a Path,
    output: &'a Path,
    target_dir: &'a Path,
    timeout: Option<Duration>,
    automatic: bool,
}

#[derive(Serialize)]
struct FailedAttempt {
    directory: PathBuf,
    rejected: Vec<build::Rejection>,
}

impl InstrumentedBuild<'_> {
    fn run(
        &self,
        mut selected: selection::Selection,
    ) -> Result<Option<(build::Built, selection::Selection)>, Failure> {
        let manifest = self.checkout.join(self.member);
        let logs = self.output.join("instrumented-build");
        let mut attempts = Vec::new();
        loop {
            for (file, source) in &selected.files {
                fs::write(authored::source_file(self.checkout, file)?, source)?;
            }
            fs::create_dir(&logs)?;
            let result = build::build(
                self.target,
                self.checkout,
                &manifest,
                self.target_dir,
                &logs,
                self.timeout,
            );
            match result {
                Ok(built) => {
                    self.save_rejections(&attempts)?;
                    return Ok(Some((built, selected)));
                }
                Err(error) if self.automatic => {
                    let rejected =
                        build::rejections(error.as_ref(), self.checkout, &selected.callee_ranges)?;
                    if rejected.is_empty() {
                        self.save_rejections(&attempts)?;
                        return Err(error);
                    }
                    let excluded = rejected.iter().map(|item| item.site.clone()).collect();
                    let next = selection::retaining(self.original, &selected, &excluded)?;
                    let directory =
                        PathBuf::from(format!("instrumented-rejected-{}", attempts.len() + 1));
                    fs::rename(&logs, self.output.join(&directory))?;
                    attempts.push(FailedAttempt {
                        directory,
                        rejected,
                    });
                    let Some(next) = next else {
                        self.save_rejections(&attempts)?;
                        return Ok(None);
                    };
                    for file in selected
                        .files
                        .keys()
                        .filter(|file| !next.files.contains_key(*file))
                    {
                        fs::write(
                            authored::source_file(self.checkout, file)?,
                            fs::read(authored::source_file(self.original, file)?)?,
                        )?;
                    }
                    selected = next;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn save_rejections(&self, attempts: &[FailedAttempt]) -> Result<(), Failure> {
        if !attempts.is_empty() {
            save_json(&self.output.join("rejected-sites.json"), attempts)?;
        }
        Ok(())
    }
}

struct ArchivedWorkspace<'a> {
    scratch: &'a Path,
    archive: &'a Path,
    revision: &'a str,
    original: &'a Path,
    member: &'a Path,
    output: &'a Path,
}

pub fn run(args: &[String]) -> Result<u8, Failure> {
    let options = Options::parse(args)?;
    let package = options
        .package
        .ok_or("cargo-runtime-gap requires --package")?;
    if !options.discover_laws && options.kind.is_none() {
        return Err("cargo-runtime-gap requires --bin or --example".into());
    }
    let manifest = manifest_directory(options.manifest.as_deref())?;
    let root = PathBuf::from(git_value(&manifest, "--show-toplevel")?).canonicalize()?;
    let revision = git_value(&root, "HEAD")?;
    let member = manifest.strip_prefix(&root)?;
    let output = options
        .output
        .as_ref()
        .ok_or("cargo-runtime-gap requires --output")?;
    fs::create_dir(output)?;
    let output = output.canonicalize()?;
    let temporary = tempfile::tempdir()?;
    let scratch = temporary.path().canonicalize()?;
    let archive = scratch.join("source.tar");
    let original = scratch.join("original");
    authored::extract_at(Some(&root), &revision, &archive, &original)?;
    if options.discover_laws {
        return laws::run(
            &options,
            package,
            &ArchivedWorkspace {
                scratch: &scratch,
                archive: &archive,
                revision: &revision,
                original: &original,
                member,
                output: &output,
            },
        );
    }
    let kind = options.kind.expect("manual target was validated");
    let target_kind = kind.cargo_kind();
    let target_name = kind.name().expect("the target is a bin or example");
    let target = Target {
        package,
        kind,
        features: &options.features,
        all_features: options.all_features,
        no_default_features: options.no_default_features,
    };
    let original_manifest = original.join(member);
    let logs = output.join("original-build");
    fs::create_dir(&logs)?;
    let original_build = build::build(
        &target,
        &original,
        &original_manifest,
        &scratch.join("original-target"),
        &logs,
        options.build_timeout,
    )?;
    save_json(
        &output.join("cargo.json"),
        &Provenance {
            revision: &revision,
            manifest: &member.join("Cargo.toml"),
            package,
            target_kind,
            target: target_name,
            features: &options.features,
            all_features: options.all_features,
            no_default_features: options.no_default_features,
            sources: &original_build.sources,
        },
    )?;
    if options.list {
        let inventory = selection::inventory(&original, &original_build.sources)?;
        save_json(&output.join("candidates.json"), &inventory)?;
        println!("{}", serde_json::to_string_pretty(&inventory)?);
        return Ok(0);
    }

    let selected = selection::select(
        &original,
        &original_build.sources,
        options.plan.as_deref(),
        &options.sources,
    )?;
    let instrumented = scratch.join("instrumented");
    authored::extract_at(Some(&root), &revision, &archive, &instrumented)?;
    let Some((instrumented_build, selected)) = (InstrumentedBuild {
        target: &target,
        original: &original,
        checkout: &instrumented,
        member,
        output: &output,
        target_dir: &scratch.join("instrumented-target"),
        timeout: options.build_timeout,
        automatic: !options.sources.is_empty(),
    })
    .run(selected)?
    else {
        return Err("no compilable runtime comparison remains; see rejected-sites.json".into());
    };
    save_json(&output.join("sites.json"), &selected.sites)?;
    if let Some(file) = selected
        .files
        .keys()
        .find(|file| !instrumented_build.sources.contains(*file))
    {
        return Err(format!("instrumented Cargo build did not use {}", file.display()).into());
    }
    let sites: Vec<_> = selected.sites.into_iter().map(|site| site.site).collect();
    runtime_gap::run_cargo(
        runtime_gap::CargoRun {
            output: &output,
            original: &original_build.executable,
            instrumented: &instrumented_build.executable,
            relative_directory: member,
            args: options.args,
            sites: &sites,
            timeout: options.timeout,
            law: None,
            declared_sites: None,
        },
        || {
            let execution = tempfile::tempdir_in(&scratch)?;
            authored::unpack(&archive, execution.path())?;
            Ok(execution)
        },
    )
}
