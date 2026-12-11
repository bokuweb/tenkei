use std::{
    error::Error,
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufRead},
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tenkei::{
    evidence::{LawEvidence, VIOLATION_PREFIX},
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
    file: PathBuf,
    revision: String,
    verdict: Verdict,
    evidence: Vec<LawEvidence>,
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

fn mutate(directory: &Path, mutation: &Mutation) -> Result<(), Box<dyn Error>> {
    if mutation.file.as_os_str().is_empty()
        || mutation
            .file
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("mutation file must be a workspace-relative path".into());
    }
    if mutation.before.is_empty() || mutation.before == mutation.after {
        return Err("mutation must replace a nonempty, different source fragment".into());
    }
    let source_path = directory.join(&mutation.file).canonicalize()?;
    if !source_path.starts_with(directory.canonicalize()?) || !source_path.is_file() {
        return Err("mutation file escapes the archived checkout".into());
    }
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Ok(wait(&mut command.spawn()?, timeout)?)
}

fn read_evidence(logs: &Path, law: &str) -> Result<Vec<LawEvidence>, Box<dyn Error>> {
    let mut evidence = std::collections::BTreeSet::new();
    for name in ["stdout.log", "stderr.log"] {
        for line in io::BufReader::new(File::open(logs.join(name))?).lines() {
            let line = line?;
            if let Some(payload) = line.trim().strip_prefix(VIOLATION_PREFIX) {
                let record: LawEvidence = serde_json::from_str(payload)?;
                if record.law == law && !record.checkpoint.trim().is_empty() {
                    evidence.insert(record);
                }
            }
        }
    }
    Ok(evidence.into_iter().collect())
}

fn flags(args: &[String]) -> Result<(PathBuf, PathBuf, PathBuf, Duration), Box<dyn Error>> {
    let mut manifest = None;
    let mut mutation = None;
    let mut output = None;
    let mut timeout = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--manifest" if manifest.is_none() => manifest = Some(value),
            "--mutation" if mutation.is_none() => mutation = Some(value),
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
    Ok((
        manifest.ok_or("authored-gap requires --manifest")?.into(),
        mutation.ok_or("authored-gap requires --mutation")?.into(),
        output.ok_or("authored-gap requires --output")?.into(),
        timeout.unwrap_or(Duration::from_secs(120)),
    ))
}

fn has_path(registry: &Registry, mutation: &Mutation) -> Result<bool, Box<dyn Error>> {
    let law = registry.get(&mutation.law)?;
    Ok(law
        .owns
        .iter()
        .any(|owned| OsStr::new(owned) == mutation.file.as_os_str()))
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
    let (manifest, mutation, output, timeout) = flags(&args[..split])?;
    let registry: Registry = serde_json::from_reader(File::open(manifest)?)?;
    let mutation: Mutation = serde_json::from_reader(File::open(mutation)?)?;
    if !has_path(&registry, &mutation)? {
        return Err("mutation file is not owned by its declared law".into());
    }

    let revision = revision()?;
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("source.tar");
    let baseline = temporary.path().join("baseline");
    let mutant = temporary.path().join("mutant");
    extract(&revision, &archive, &baseline)?;
    extract(&revision, &archive, &mutant)?;
    mutate(&mutant, &mutation)?;
    fs::create_dir(&output)?;

    let mut evidence = Vec::new();
    let verdict = match execute(command, &baseline, &output.join("baseline"), timeout)? {
        Run::Finished(status) if status.success() => {
            let logs = output.join("mutant");
            match execute(command, &mutant, &logs, timeout)? {
                Run::Finished(status) if status.success() => Verdict::Survived,
                Run::Finished(status) if status.code().is_none() => Verdict::UnattributedFailure,
                Run::Finished(_) => {
                    evidence = read_evidence(&logs, &mutation.law)?;
                    if evidence.is_empty() {
                        Verdict::UnattributedFailure
                    } else {
                        Verdict::Caught
                    }
                }
                Run::Timeout => Verdict::Timeout,
            }
        }
        _ => Verdict::BaselineFailed,
    };
    let exit = verdict.exit();
    let report = Report {
        law: mutation.law,
        file: mutation.file,
        revision,
        verdict,
        evidence,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit)
}
