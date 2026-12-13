mod catalog;
mod observation;

use std::{
    collections::BTreeSet,
    error::Error,
    fs::{self, File},
    io::{self, BufRead},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tenkei::{
    evidence::{LawEvidence, OBSERVATION_CAPTURE_ENV, RoutedLawEvidence, VIOLATION_PREFIX},
    process::{self, Completion as Run},
    registry::Registry,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mutation {
    law: String,
    file: PathBuf,
    before: String,
    after: String,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Caught,
    Survived,
    UnattributedFailure,
    Timeout,
    BaselineFailed,
    DoesNotApply,
    NoMutants,
}

impl Verdict {
    fn exit(&self) -> i32 {
        match self {
            Self::Caught => 0,
            Self::Survived | Self::DoesNotApply => 1,
            Self::UnattributedFailure => 2,
            Self::Timeout => 3,
            Self::BaselineFailed => 4,
            Self::NoMutants => 5,
        }
    }
}

#[derive(Serialize)]
struct Report {
    law: String,
    file: Option<PathBuf>,
    files: Vec<PathBuf>,
    revision: String,
    verdict: Verdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation_diagnostic: Option<observation::Diagnostic>,
    #[serde(flatten)]
    evidence: Evidence,
}

#[derive(Default, Serialize)]
struct Evidence {
    #[serde(rename = "evidence")]
    legacy: BTreeSet<LawEvidence>,
    #[serde(rename = "routed_evidence", skip_serializing_if = "BTreeSet::is_empty")]
    routed: BTreeSet<RoutedLawEvidence>,
}

impl Evidence {
    fn reproducibly_detects(&self, law: &str) -> bool {
        self.routed
            .iter()
            .any(|verdict| verdict.supports_reproducible_detection(law))
    }
}

fn revision() -> Result<String, Box<dyn Error>> {
    let result = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .output()?;
    if !result.status.success() {
        return Err("authored-gap requires a committed Git checkout".into());
    }
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}

fn extract(revision: &str, archive: &Path, directory: &Path) -> Result<(), Box<dyn Error>> {
    extract_at(None, revision, archive, directory)
}

pub(crate) fn extract_at(
    root: Option<&Path>,
    revision: &str,
    archive: &Path,
    directory: &Path,
) -> Result<(), Box<dyn Error>> {
    if !archive.exists() {
        let mut command = Command::new("git");
        if let Some(root) = root {
            command.current_dir(root);
        }
        if !command
            .args(["archive", "--format=tar", "--output"])
            .arg(archive)
            .arg(revision)
            .status()?
            .success()
        {
            return Err("could not archive the committed checkout".into());
        }
    }
    fs::create_dir(directory)?;
    unpack(archive, directory)
}

pub(crate) fn unpack(archive: &Path, directory: &Path) -> Result<(), Box<dyn Error>> {
    if !Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(directory)
        .status()?
        .success()
    {
        return Err("could not extract the test checkout".into());
    }
    Ok(())
}

pub(crate) fn source_file(directory: &Path, file: &Path) -> Result<PathBuf, Box<dyn Error>> {
    if file.as_os_str().is_empty()
        || file
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("mutation file must be a workspace-relative path".into());
    }
    let mut path = directory.to_owned();
    for part in file.components() {
        path.push(part.as_os_str());
        if fs::symlink_metadata(&path)?.file_type().is_symlink() {
            return Err("mutation file must not traverse a symbolic link".into());
        }
    }
    if !path.is_file() {
        return Err("mutation file must be a regular file in the archived checkout".into());
    }
    Ok(path)
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum NonApplication {
    SourceMissing,
    FragmentMissing,
    FragmentRepeated,
}

#[derive(Serialize)]
struct Site {
    line: usize,
    end_line: usize,
    position: usize,
}

struct Replacement {
    path: PathBuf,
    updated: String,
    site: Site,
}

fn prepare_replacement(
    directory: &Path,
    file: &Path,
    before: &str,
    after: &str,
) -> Result<Result<Replacement, NonApplication>, Box<dyn Error>> {
    if before.is_empty() || before == after {
        return Err("mutation must replace a nonempty, different source fragment".into());
    }
    let source_path = match source_file(directory, file) {
        Ok(path) => path,
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            return Ok(Err(NonApplication::SourceMissing));
        }
        Err(error) => return Err(error),
    };
    let mut source = fs::read_to_string(&source_path)?;
    let mut locations = source
        .char_indices()
        .filter_map(|(offset, _)| source[offset..].starts_with(before).then_some(offset));
    let Some(offset) = locations.next() else {
        return Ok(Err(NonApplication::FragmentMissing));
    };
    if locations.next().is_some() {
        return Ok(Err(NonApplication::FragmentRepeated));
    }
    let line = source[..offset]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1;
    let site = Site {
        line,
        end_line: line + before.bytes().filter(|byte| *byte == b'\n').count(),
        position: source[..offset].encode_utf16().count(),
    };
    source.replace_range(offset..offset + before.len(), after);
    Ok(Ok(Replacement {
        path: source_path,
        updated: source,
        site,
    }))
}

fn mutate(directory: &Path, mutation: &Mutation) -> Result<(), Box<dyn Error>> {
    match prepare_replacement(directory, &mutation.file, &mutation.before, &mutation.after)? {
        Ok(replacement) => Ok(fs::write(replacement.path, replacement.updated)?),
        Err(NonApplication::SourceMissing) => {
            Err("mutation file is missing in the archived checkout".into())
        }
        Err(NonApplication::FragmentMissing) => Err("mutation fragment did not match".into()),
        Err(NonApplication::FragmentRepeated) => {
            Err("mutation fragment matched more than once".into())
        }
    }
}

fn execute(
    args: &[String],
    directory: &Path,
    logs: &Path,
    timeout: Duration,
    require_reproducible: bool,
    observe: bool,
) -> Result<Run, Box<dyn Error>> {
    fs::create_dir(logs)?;
    let mut command = Command::new(&args[0]);
    command
        .args(&args[1..])
        .current_dir(directory)
        .env("CARGO_TARGET_DIR", directory.join("target"))
        .stdin(Stdio::null())
        .stdout(File::create(logs.join("stdout.log"))?)
        .stderr(File::create(logs.join("stderr.log"))?);
    if require_reproducible {
        command.env("RUST_TEST_NOCAPTURE", "1");
    }
    if observe {
        command.env(
            OBSERVATION_CAPTURE_ENV,
            std::path::absolute(logs)?.join(observation::CAPTURE_FILE),
        );
    } else {
        command.env_remove(OBSERVATION_CAPTURE_ENV);
    }
    Ok(process::run(&mut command, Some(timeout))?)
}

fn read_evidence(logs: &Path, law: &str, routed: bool) -> Result<Evidence, Box<dyn Error>> {
    let mut evidence = Evidence::default();
    for name in ["stdout.log", "stderr.log"] {
        for line in io::BufReader::new(File::open(logs.join(name))?).lines() {
            let line = line?;
            if let Some(payload) = line.trim().strip_prefix(VIOLATION_PREFIX) {
                let record: LawEvidence = serde_json::from_str(payload)?;
                if record.law == law && !record.checkpoint.trim().is_empty() {
                    evidence.legacy.insert(record);
                }
            } else if routed
                && let Some(record) = RoutedLawEvidence::parse_line(&line)?
                && record.witness.law == law
            {
                evidence.routed.insert(record);
            }
        }
    }
    Ok(evidence)
}

enum Edit {
    Replacement(PathBuf),
    Patch { path: PathBuf, law: String },
    Catalog { directory: PathBuf, law: String },
}

struct Options {
    manifest: PathBuf,
    edit: Edit,
    output: PathBuf,
    timeout: Duration,
    require_reproducible: bool,
    observe: bool,
}

fn flags(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let mut manifest = None;
    let mut mutation = None;
    let mut patch = None;
    let mut catalog = None;
    let mut law = None;
    let mut output = None;
    let mut timeout = None;
    let mut require_reproducible = false;
    let mut observe = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if flag == "--require-reproducible" && !require_reproducible {
            require_reproducible = true;
            continue;
        }
        if flag == "--observe" && !observe {
            observe = true;
            continue;
        }
        let value = args
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--manifest" if manifest.is_none() => manifest = Some(value),
            "--mutation" if mutation.is_none() => mutation = Some(value),
            "--patch" if patch.is_none() => patch = Some(value),
            "--catalog" if catalog.is_none() => catalog = Some(value),
            "--law" if law.is_none() => law = Some(value),
            "--output" if output.is_none() => output = Some(value),
            "--timeout-ms" if timeout.is_none() => {
                let duration: u64 = value.parse()?;
                if duration == 0 {
                    return Err("timeout must be positive".into());
                }
                timeout = Some(Duration::from_millis(duration));
            }
            _ => return Err(format!("invalid authored-gap option: {flag}").into()),
        }
    }
    let edit = match (mutation, patch, catalog, law) {
        (Some(path), None, None, None) => Edit::Replacement(path.into()),
        (None, Some(path), None, Some(law)) => Edit::Patch {
            path: path.into(),
            law: law.clone(),
        },
        (None, None, Some(directory), Some(law)) => Edit::Catalog {
            directory: directory.into(),
            law: law.clone(),
        },
        _ => {
            return Err(
                "authored-gap requires --mutation, --patch with --law, or --catalog with --law"
                    .into(),
            );
        }
    };
    Ok(Options {
        manifest: manifest.ok_or("authored-gap requires --manifest")?.into(),
        edit,
        output: output.ok_or("authored-gap requires --output")?.into(),
        timeout: timeout.unwrap_or(Duration::from_secs(120)),
        require_reproducible,
        observe,
    })
}

fn check_ownership(
    registry: &Registry,
    law: &str,
    files: &[PathBuf],
) -> Result<(), Box<dyn Error>> {
    let law = registry.get(law)?;
    for file in files {
        if !law
            .owns
            .iter()
            .any(|owned| file.as_os_str() == Path::new(owned).as_os_str())
        {
            return Err(format!(
                "mutation file is not owned by its declared law: {}",
                file.display()
            )
            .into());
        }
    }
    Ok(())
}

fn git_apply(
    directory: &Path,
    scratch: &Path,
    patch: &Path,
    flags: &[&str],
) -> Result<Vec<u8>, Box<dyn Error>> {
    let output = Command::new("git")
        .args(["apply", "--whitespace=nowarn", "--no-ignore-whitespace"])
        .args(flags)
        .arg("--")
        .arg(patch)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CEILING_DIRECTORIES", scratch)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "git apply failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(output.stdout)
}

fn apply_patch(
    directory: &Path,
    scratch: &Path,
    path: &Path,
    registry: &Registry,
    law: &str,
) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let patch = scratch.join("mutation.patch");
    fs::copy(path, &patch)?;
    if !git_apply(directory, scratch, &patch, &["--summary"])?.is_empty() {
        return Err(
            "authored patch may only edit existing files without changing file modes".into(),
        );
    }
    let stats = git_apply(directory, scratch, &patch, &["--numstat", "-z"])?;
    let stats = std::str::from_utf8(stats.strip_suffix(&[0]).ok_or("patch has no file edits")?)?;
    let mut files = BTreeSet::new();
    for record in stats.split('\0') {
        let mut fields = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(file)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err("invalid git apply file statistics".into());
        };
        let added: u64 = added.parse()?;
        let removed: u64 = removed.parse()?;
        if added == 0 && removed == 0 {
            return Err("patch entries must change file contents".into());
        }
        files.insert(PathBuf::from(file));
    }
    let files: Vec<_> = files.into_iter().collect();
    check_ownership(registry, law, &files)?;
    for file in &files {
        source_file(directory, file)?;
    }
    git_apply(directory, scratch, &patch, &["--check"])?;
    git_apply(directory, scratch, &patch, &[])?;
    Ok(files)
}

struct TestRun<'a> {
    command: &'a [String],
    law: &'a str,
    timeout: Duration,
    require_reproducible: bool,
    observe: bool,
}

impl TestRun<'_> {
    fn run(&self, directory: &Path, logs: &Path) -> Result<Run, Box<dyn Error>> {
        execute(
            self.command,
            directory,
            logs,
            self.timeout,
            self.require_reproducible,
            self.observe,
        )
    }

    fn baseline_passes(&self, directory: &Path, logs: &Path) -> Result<bool, Box<dyn Error>> {
        match self.run(directory, logs)? {
            Run::Exited(status) if status.success() => {
                let evidence = read_evidence(logs, self.law, self.require_reproducible)?;
                Ok(evidence.legacy.is_empty() && !evidence.reproducibly_detects(self.law))
            }
            _ => Ok(false),
        }
    }

    fn evaluate(
        &self,
        directory: &Path,
        logs: &Path,
    ) -> Result<(Verdict, Evidence), Box<dyn Error>> {
        let mut evidence = Evidence::default();
        let verdict = match self.run(directory, logs)? {
            Run::Exited(status) if status.success() => Verdict::Survived,
            Run::Exited(status) if status.code().is_none() => Verdict::UnattributedFailure,
            Run::Exited(_) => {
                evidence = read_evidence(logs, self.law, self.require_reproducible)?;
                let detected = if self.require_reproducible {
                    evidence.reproducibly_detects(self.law)
                } else {
                    !evidence.legacy.is_empty()
                };
                if detected {
                    Verdict::Caught
                } else {
                    Verdict::UnattributedFailure
                }
            }
            Run::TimedOut => Verdict::Timeout,
        };
        Ok((verdict, evidence))
    }
}

pub fn run(args: &[String]) -> Result<i32, Box<dyn Error>> {
    let split = args
        .iter()
        .position(|arg| arg == "--")
        .ok_or("authored-gap requires -- <test command>")?;
    let command = &args[split + 1..];
    if command.is_empty() {
        return Err("authored-gap requires a test command".into());
    }
    let Options {
        manifest,
        edit,
        output,
        timeout,
        require_reproducible,
        observe,
    } = flags(&args[..split])?;
    let registry: Registry = serde_json::from_reader(File::open(manifest)?)?;
    let revision = revision()?;
    let temporary = tempfile::tempdir()?;
    let scratch = temporary.path().canonicalize()?;
    let edit = match edit {
        Edit::Catalog { directory, law } => {
            return catalog::run(
                &directory,
                &registry,
                &scratch,
                &revision,
                &output,
                TestRun {
                    command,
                    law: &law,
                    timeout,
                    require_reproducible,
                    observe,
                },
            );
        }
        _ => edit,
    };
    let archive = scratch.join("source.tar");
    let baseline = scratch.join("baseline");
    let mutant = scratch.join("mutant");
    extract(&revision, &archive, &baseline)?;
    extract(&revision, &archive, &mutant)?;
    let (law, files) = match edit {
        Edit::Replacement(path) => {
            let mutation: Mutation = serde_json::from_reader(File::open(path)?)?;
            check_ownership(
                &registry,
                &mutation.law,
                std::slice::from_ref(&mutation.file),
            )?;
            mutate(&mutant, &mutation)?;
            (mutation.law, vec![mutation.file])
        }
        Edit::Patch { path, law } => {
            let files = apply_patch(&mutant, &scratch, &path, &registry, &law)?;
            (law, files)
        }
        Edit::Catalog { .. } => unreachable!("catalog dispatches before single mutation"),
    };
    fs::create_dir(&output)?;

    let runner = TestRun {
        command,
        law: &law,
        timeout,
        require_reproducible,
        observe,
    };
    let (verdict, evidence, observation_diagnostic) =
        if runner.baseline_passes(&baseline, &output.join("baseline"))? {
            let clean = observation::CleanObservations::repeat_baseline(
                &runner, &scratch, &archive, &revision, &output,
            );
            let logs = output.join("mutant");
            let (verdict, evidence) = runner.evaluate(&mutant, &logs)?;
            let diagnostic = clean
                .filter(|_| matches!(verdict, Verdict::Survived))
                .map(|clean| clean.compare(&logs, &law));
            (verdict, evidence, diagnostic)
        } else {
            (Verdict::BaselineFailed, Evidence::default(), None)
        };
    let exit = verdict.exit();
    let report = Report {
        law,
        file: (files.len() == 1).then(|| files[0].clone()),
        files,
        revision,
        verdict,
        observation_diagnostic,
        evidence,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit)
}
