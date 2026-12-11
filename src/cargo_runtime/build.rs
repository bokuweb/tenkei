use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use super::diagnostics;
use serde::Deserialize;
use tenkei::{
    mutation::{ACTIVE_MUTATION_ENV, RUNTIME_CAPTURE_ENV},
    process::{self, Completion},
};

type Failure = Box<dyn Error>;

pub(super) use super::diagnostics::Rejection;

#[derive(Debug)]
struct BuildFailed {
    stdout: PathBuf,
    stderr: PathBuf,
    workspace: PathBuf,
}

impl fmt::Display for BuildFailed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "cargo build failed (exit status 101); see {} and {}",
            self.stdout.display(),
            self.stderr.display(),
        )
    }
}

impl Error for BuildFailed {}

pub(super) fn rejections(
    error: &(dyn Error + 'static),
    checkout: &Path,
    callee_ranges: &BTreeMap<PathBuf, BTreeMap<(usize, usize), String>>,
) -> Result<Vec<Rejection>, Failure> {
    let Some(failure) = error.downcast_ref::<BuildFailed>() else {
        return Ok(Vec::new());
    };
    let checkout = checkout.canonicalize()?;
    let output = BufReader::new(File::open(&failure.stdout)?);
    Ok(diagnostics::rejections(
        output,
        &checkout,
        &failure.workspace,
        callee_ranges,
    )?)
}

pub(super) enum Kind<'a> {
    Bin(&'a str),
    Example(&'a str),
}

impl<'a> Kind<'a> {
    fn name(&self) -> &'a str {
        match self {
            Self::Bin(name) | Self::Example(name) => name,
        }
    }

    fn cargo_kind(&self) -> &'static str {
        match self {
            Self::Bin(_) => "bin",
            Self::Example(_) => "example",
        }
    }
}

pub(super) struct Target<'a> {
    pub(super) package: &'a str,
    pub(super) kind: Kind<'a>,
    pub(super) features: &'a [String],
    pub(super) all_features: bool,
    pub(super) no_default_features: bool,
}

pub(super) struct Built {
    pub(super) executable: PathBuf,
    pub(super) sources: BTreeSet<PathBuf>,
}

#[derive(Deserialize)]
struct Metadata {
    workspace_root: PathBuf,
    workspace_members: BTreeSet<String>,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    manifest_path: PathBuf,
    targets: Vec<CargoTarget>,
}

#[derive(Deserialize, PartialEq)]
struct CargoTarget {
    name: String,
    kind: Vec<String>,
    crate_types: Vec<String>,
    src_path: PathBuf,
}

#[derive(Deserialize)]
struct Artifact {
    package_id: String,
    manifest_path: PathBuf,
    target: CargoTarget,
    executable: Option<PathBuf>,
}

pub(super) fn build(
    target: &Target<'_>,
    checkout: &Path,
    manifest_dir: &Path,
    target_dir: &Path,
    log_dir: &Path,
    timeout: Option<Duration>,
) -> Result<Built, Failure> {
    let checkout = checkout.canonicalize()?;
    let manifest_dir = manifest_dir.canonicalize()?;
    let manifest = manifest_dir.join("Cargo.toml").canonicalize()?;
    inside(&checkout, &manifest, "Cargo manifest")?;
    fs::create_dir_all(target_dir)?;
    let target_dir = target_dir.canonicalize()?;

    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(&manifest_dir)
        .args([
            "metadata",
            "--locked",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .env_remove(ACTIVE_MUTATION_ENV)
        .env_remove(RUNTIME_CAPTURE_ENV);
    let metadata_file = log_dir.join("metadata.json");
    run_logged(
        &mut cargo,
        Stage::Metadata,
        &metadata_file,
        &log_dir.join("metadata.stderr.log"),
        timeout,
    )?;
    let metadata: Metadata = serde_json::from_reader(File::open(metadata_file)?)?;
    let workspace = metadata.workspace_root.canonicalize()?;
    inside(&checkout, &workspace, "Cargo workspace")?;
    let package = select_package(&metadata, target.package)?;
    inside(
        &checkout,
        &package.manifest_path.canonicalize()?,
        "Cargo package manifest",
    )?;
    let selected = select_target(package, &target.kind)?;
    let root_source = inside(
        &checkout,
        &selected.src_path.canonicalize()?,
        "Cargo target source",
    )?
    .to_path_buf();

    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(&manifest_dir)
        .args([
            "build",
            "--locked",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(&manifest)
        .arg("--package")
        .arg(&package.id)
        .arg(format!("--{}", target.kind.cargo_kind()))
        .arg(target.kind.name())
        .arg("--target-dir")
        .arg(&target_dir)
        .env("CARGO_BUILD_BUILD_DIR", target_dir.join("intermediate"))
        .env("CARGO_BUILD_DEP_INFO_BASEDIR", &checkout)
        .env_remove(ACTIVE_MUTATION_ENV)
        .env_remove(RUNTIME_CAPTURE_ENV);
    for feature in target.features {
        cargo.arg("--features").arg(feature);
    }
    if target.all_features {
        cargo.arg("--all-features");
    }
    if target.no_default_features {
        cargo.arg("--no-default-features");
    }
    let stdout = log_dir.join("stdout.jsonl");
    run_logged(
        &mut cargo,
        Stage::Build(&workspace),
        &stdout,
        &log_dir.join("stderr.log"),
        timeout,
    )?;

    let recorded = executable(BufReader::new(File::open(stdout)?), package, selected)?;
    let executable = recorded.canonicalize()?;
    inside(&target_dir, &executable, "Cargo executable")?;
    if !executable.is_file() {
        return Err("Cargo executable artifact is not a regular file".into());
    }
    let sources = source_files(&recorded, &checkout, &target_dir)?;
    if !sources.contains(&root_source) {
        return Err(format!(
            "Cargo dep-info does not include the selected target source {}",
            root_source.display()
        )
        .into());
    }
    Ok(Built {
        executable,
        sources,
    })
}

fn inside<'a>(root: &Path, path: &'a Path, label: &str) -> Result<&'a Path, Failure> {
    path.strip_prefix(root)
        .map_err(|_| format!("{label} is outside {}: {}", root.display(), path.display()).into())
}

fn select_package<'a>(metadata: &'a Metadata, name: &str) -> Result<&'a Package, Failure> {
    let mut matching = metadata
        .packages
        .iter()
        .filter(|package| package.name == name && metadata.workspace_members.contains(&package.id));
    match (matching.next(), matching.next()) {
        (Some(package), None) => Ok(package),
        (None, _) => Err(format!("Cargo workspace member {name:?} was not found").into()),
        _ => Err(format!("Cargo workspace member {name:?} is ambiguous").into()),
    }
}

fn select_target<'a>(package: &'a Package, kind: &Kind<'_>) -> Result<&'a CargoTarget, Failure> {
    let mut matching = package.targets.iter().filter(|target| {
        target.name == kind.name() && target.kind.iter().any(|value| value == kind.cargo_kind())
    });
    match (matching.next(), matching.next()) {
        (Some(target), None) if target.crate_types.iter().any(|value| value == "bin") => Ok(target),
        _ => Err(format!(
            "expected one executable Cargo {} target {:?} in package {:?}",
            kind.cargo_kind(),
            kind.name(),
            package.name
        )
        .into()),
    }
}

enum Stage<'a> {
    Metadata,
    Build(&'a Path),
}

fn run_logged(
    command: &mut Command,
    stage: Stage<'_>,
    stdout: &Path,
    stderr: &Path,
    timeout: Option<Duration>,
) -> Result<(), Failure> {
    let description = match stage {
        Stage::Metadata => "cargo metadata",
        Stage::Build(_) => "cargo build",
    };
    command
        .stdin(Stdio::null())
        .stdout(File::create(stdout)?)
        .stderr(File::create(stderr)?);
    match process::run(command, timeout) {
        Ok(Completion::Exited(status)) if status.success() => Ok(()),
        Ok(Completion::Exited(status)) => {
            if let Stage::Build(workspace) = stage
                && status.code() == Some(101)
            {
                return Err(Box::new(BuildFailed {
                    stdout: stdout.to_path_buf(),
                    stderr: stderr.to_path_buf(),
                    workspace: workspace.to_path_buf(),
                }));
            }
            Err(format!(
                "{description} failed ({status}); see {} and {}",
                stdout.display(),
                stderr.display()
            )
            .into())
        }
        Ok(Completion::TimedOut) => Err(format!(
            "{description} timed out; see {} and {}",
            stdout.display(),
            stderr.display()
        )
        .into()),
        Err(error) => Err(format!("run {description}: {error}").into()),
    }
}

fn executable(
    output: impl BufRead,
    package: &Package,
    target: &CargoTarget,
) -> Result<PathBuf, Failure> {
    let mut paths = BTreeSet::new();
    for line in output.split(b'\n') {
        let line = line?;
        // A proc macro or compiler wrapper may write user output between Cargo messages.
        if let Ok(message) = serde_json::from_slice::<serde_json::Value>(&line)
            && message["reason"] == "compiler-artifact"
        {
            let artifact: Artifact = serde_json::from_value(message)?;
            if artifact.package_id == package.id
                && artifact.manifest_path == package.manifest_path
                && artifact.target == *target
                && let Some(path) = artifact.executable
            {
                paths.insert(path);
            }
        }
    }
    if paths.len() == 1 {
        return Ok(paths.pop_first().expect("one executable was found"));
    }
    Err(format!(
        "expected one executable compiler artifact for {} in package {}, found {}",
        target.name,
        package.name,
        paths.len()
    )
    .into())
}

fn source_files(
    executable: &Path,
    checkout: &Path,
    target_dir: &Path,
) -> Result<BTreeSet<PathBuf>, Failure> {
    let dep_info = executable.with_extension("d");
    let text = fs::read_to_string(&dep_info)
        .map_err(|error| format!("read Cargo dep-info {}: {error}", dep_info.display()))?;
    let mut sources = BTreeSet::new();
    for path in dependencies(&text)? {
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let path = checkout.join(path);
        // Cargo retains absolute paths for dependencies outside the supplied base.
        if !path.starts_with(checkout) || path.starts_with(target_dir) {
            continue;
        }
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("resolve Cargo input {}: {error}", path.display()))?;
        if let Ok(relative) = canonical.strip_prefix(checkout)
            && !canonical.starts_with(target_dir)
            && canonical.is_file()
        {
            sources.insert(relative.to_path_buf());
        }
    }
    Ok(sources)
}

fn dependencies(text: &str) -> Result<Vec<PathBuf>, Failure> {
    // Cargo writes a single rule for the final artifact. A drive colon or a
    // colon inside a filename is distinct from a colon followed by whitespace.
    let start = text
        .find(|character: char| !character.is_whitespace())
        .ok_or("empty Cargo dep-info")?;
    let separator = text.as_bytes()[start..]
        .windows(2)
        .position(|pair| pair[0] == b':' && pair[1].is_ascii_whitespace())
        .ok_or("Cargo dep-info is missing its artifact rule")?;
    let payload = &text[start + separator + 1..];
    let mut paths = Vec::new();
    let mut path = String::new();
    let mut chars = payload.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' if chars.peek().is_some_and(|next| next.is_ascii_whitespace()) => {
                match chars.next() {
                    Some('\n') => finish_path(&mut paths, &mut path),
                    Some('\r') if chars.peek() == Some(&'\n') => {
                        chars.next();
                        finish_path(&mut paths, &mut path);
                    }
                    Some(escaped) => path.push(escaped),
                    None => unreachable!("peek matched whitespace"),
                }
            }
            '\n' => break,
            character if character.is_ascii_whitespace() => finish_path(&mut paths, &mut path),
            character => path.push(character),
        }
    }
    finish_path(&mut paths, &mut path);
    Ok(paths)
}

fn finish_path(paths: &mut Vec<PathBuf>, path: &mut String) {
    if !path.is_empty() {
        paths.push(PathBuf::from(std::mem::take(path)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cargo_paths_without_treating_filename_punctuation_as_make_syntax() {
        let dep_info = concat!(
            "C:/build/with\\ space/target/debug/app: src/main.rs ",
            "src/with\\ space\\ #\\ $\\ :\\ back\\slash.rs /other/project/dep.rs\n",
            "phony.rs:\n",
        );
        assert_eq!(
            dependencies(dep_info).unwrap(),
            [
                PathBuf::from("src/main.rs"),
                PathBuf::from(r"src/with space # $ : back\slash.rs"),
                PathBuf::from("/other/project/dep.rs"),
            ]
        );
    }

    #[test]
    fn reads_wrapped_dependency_lines_and_rejects_missing_rule() {
        assert_eq!(
            dependencies("app:\tmain.rs \\\r\n    child:\\ module.rs \\\n\tother.rs\r\n").unwrap(),
            ["main.rs", "child: module.rs", "other.rs"].map(PathBuf::from)
        );
        assert!(dependencies("bad dep-info").is_err());
    }
}
