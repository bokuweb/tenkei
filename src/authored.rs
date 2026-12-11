use std::{
    collections::BTreeSet,
    error::Error,
    fs::{self, File},
    io::{self, BufRead},
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tenkei::{
    evidence::{LawEvidence, RoutedLawEvidence, VIOLATION_PREFIX},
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

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Caught,
    Survived,
    UnattributedFailure,
    Timeout,
    BaselineFailed,
}

impl Verdict {
    fn exit(&self) -> i32 {
        match self {
            Self::Caught => 0,
            Self::Survived => 1,
            Self::UnattributedFailure => 2,
            Self::Timeout => 3,
            Self::BaselineFailed => 4,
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

enum Run {
    Finished(ExitStatus),
    Timeout,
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
    if !archive.exists()
        && !Command::new("git")
            .args(["archive", "--format=tar", "--output"])
            .arg(archive)
            .arg(revision)
            .status()?
            .success()
    {
        return Err("could not archive the committed checkout".into());
    }
    fs::create_dir(directory)?;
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

fn source_file(directory: &Path, file: &Path) -> Result<PathBuf, Box<dyn Error>> {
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

fn mutate(directory: &Path, mutation: &Mutation) -> Result<(), Box<dyn Error>> {
    if mutation.before.is_empty() || mutation.before == mutation.after {
        return Err("mutation must replace a nonempty, different source fragment".into());
    }
    let source_path = source_file(directory, &mutation.file)?;
    let source = fs::read_to_string(&source_path)?;
    let mut locations = source.char_indices().filter_map(|(offset, _)| {
        source[offset..]
            .starts_with(&mutation.before)
            .then_some(offset)
    });
    let offset = locations.next().ok_or("mutation fragment did not match")?;
    if locations.next().is_some() {
        return Err("mutation fragment matched more than once".into());
    }
    let mut updated = source;
    updated.replace_range(offset..offset + mutation.before.len(), &mutation.after);
    fs::write(source_path, updated)?;
    Ok(())
}

fn wait(child: &mut Child, timeout: Duration) -> io::Result<Run> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Run::Finished(status));
        }
        if started.elapsed() >= timeout {
            stop_child(child);
            child.wait()?;
            return Ok(Run::Timeout);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn stop_child(child: &mut Child) {
    // The child started a dedicated process group. Terminate only that group.
    if let Ok(pid) = i32::try_from(child.id()) {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

#[cfg(not(unix))]
fn stop_child(child: &mut Child) {
    let _ = child.kill();
}

fn execute(
    args: &[String],
    directory: &Path,
    logs: &Path,
    timeout: Duration,
    require_reproducible: bool,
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Ok(wait(&mut command.spawn()?, timeout)?)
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
}

struct Options {
    manifest: PathBuf,
    edit: Edit,
    output: PathBuf,
    timeout: Duration,
    require_reproducible: bool,
}

fn flags(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let mut manifest = None;
    let mut mutation = None;
    let mut patch = None;
    let mut law = None;
    let mut output = None;
    let mut timeout = None;
    let mut require_reproducible = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if flag == "--require-reproducible" && !require_reproducible {
            require_reproducible = true;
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
    let edit = match (mutation, patch, law) {
        (Some(path), None, None) => Edit::Replacement(path.into()),
        (None, Some(path), Some(law)) => Edit::Patch {
            path: path.into(),
            law: law.clone(),
        },
        _ => return Err("authored-gap requires --mutation or --patch with --law".into()),
    };
    Ok(Options {
        manifest: manifest.ok_or("authored-gap requires --manifest")?.into(),
        edit,
        output: output.ok_or("authored-gap requires --output")?.into(),
        timeout: timeout.unwrap_or(Duration::from_secs(120)),
        require_reproducible,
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
    } = flags(&args[..split])?;
    let registry: Registry = serde_json::from_reader(File::open(manifest)?)?;
    let revision = revision()?;
    let temporary = tempfile::tempdir()?;
    let scratch = temporary.path().canonicalize()?;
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
    };
    fs::create_dir(&output)?;

    let mut evidence = Evidence::default();
    let baseline_logs = output.join("baseline");
    let baseline_passed = match execute(
        command,
        &baseline,
        &baseline_logs,
        timeout,
        require_reproducible,
    )? {
        Run::Finished(status) if status.success() => {
            let baseline = read_evidence(&baseline_logs, &law, require_reproducible)?;
            baseline.legacy.is_empty() && !baseline.reproducibly_detects(&law)
        }
        _ => false,
    };
    let verdict = if baseline_passed {
        let logs = output.join("mutant");
        match execute(command, &mutant, &logs, timeout, require_reproducible)? {
            Run::Finished(status) if status.success() => Verdict::Survived,
            Run::Finished(status) if status.code().is_none() => Verdict::UnattributedFailure,
            Run::Finished(_) => {
                evidence = read_evidence(&logs, &law, require_reproducible)?;
                let detected = if require_reproducible {
                    evidence.reproducibly_detects(&law)
                } else {
                    !evidence.legacy.is_empty()
                };
                if detected {
                    Verdict::Caught
                } else {
                    Verdict::UnattributedFailure
                }
            }
            Run::Timeout => Verdict::Timeout,
        }
    } else {
        Verdict::BaselineFailed
    };
    let exit = verdict.exit();
    let report = Report {
        law,
        file: (files.len() == 1).then(|| files[0].clone()),
        files,
        revision,
        verdict,
        evidence,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit)
}
