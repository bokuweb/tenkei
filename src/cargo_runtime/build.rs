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
    operation: &'static str,
}

impl fmt::Display for BuildFailed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} failed (exit status 101); see {} and {}",
            self.operation,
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
    LibTest,
    IntegrationTest(&'a str),
}

impl<'a> Kind<'a> {
    pub(super) fn name(&self) -> Option<&'a str> {
        match self {
            Self::Bin(name) | Self::Example(name) | Self::IntegrationTest(name) => Some(name),
            Self::LibTest => None,
        }
    }

    pub(super) fn cargo_kind(&self) -> &'static str {
        match self {
            Self::Bin(_) => "bin",
            Self::Example(_) => "example",
            Self::LibTest => "lib",
            Self::IntegrationTest(_) => "test",
        }
    }

    fn is_test(&self) -> bool {
        matches!(self, Self::LibTest | Self::IntegrationTest(_))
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
    pub(super) package_directory: PathBuf,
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

impl CargoTarget {
    fn is_library(&self) -> bool {
        self.kind.iter().any(|kind| {
            matches!(
                kind.as_str(),
                "lib" | "rlib" | "dylib" | "staticlib" | "cdylib" | "proc-macro"
            )
        })
    }
}

#[derive(Deserialize)]
struct Artifact {
    package_id: String,
    manifest_path: PathBuf,
    target: CargoTarget,
    executable: Option<PathBuf>,
    profile: Profile,
    filenames: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct Profile {
    test: bool,
}

struct Artifacts {
    executable: PathBuf,
    library_dep_info: BTreeSet<PathBuf>,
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
    let package_manifest = package.manifest_path.canonicalize()?;
    let package_directory = inside(&checkout, &package_manifest, "Cargo package manifest")?
        .parent()
        .ok_or("Cargo package manifest has no parent directory")?
        .to_path_buf();
    let selected = select_target(package, &target.kind)?;
    let root_source = inside(
        &checkout,
        &selected.src_path.canonicalize()?,
        "Cargo target source",
    )?
    .to_path_buf();

    let mut cargo = Command::new("cargo");
    let operation = if target.kind.is_test() {
        cargo.args(["test", "--no-run"]);
        "cargo test --no-run"
    } else {
        cargo.arg("build");
        "cargo build"
    };
    cargo
        .current_dir(&manifest_dir)
        .args(["--locked", "--message-format=json", "--manifest-path"])
        .arg(&manifest)
        .arg("--package")
        .arg(&package.id)
        .arg(format!("--{}", target.kind.cargo_kind()));
    if let Some(name) = target.kind.name() {
        cargo.arg(name);
    }
    cargo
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
        Stage::Build {
            workspace: &workspace,
            operation,
        },
        &stdout,
        &log_dir.join("stderr.log"),
        timeout,
    )?;

    let artifacts = artifacts(
        BufReader::new(File::open(stdout)?),
        package,
        selected,
        &target.kind,
    )?;
    let executable = artifacts.executable.canonicalize()?;
    inside(&target_dir, &executable, "Cargo executable")?;
    if !executable.is_file() {
        return Err("Cargo executable artifact is not a regular file".into());
    }
    let source_base = if target.kind.is_test() {
        &workspace
    } else {
        &checkout
    };
    let executable_dep_info = artifacts.executable.with_extension("d");
    let mut sources = source_files(&executable_dep_info, source_base, &checkout, &target_dir)?;
    if !sources.contains(&root_source) {
        return Err(format!(
            "Cargo dep-info does not include the selected target source {}",
            root_source.display()
        )
        .into());
    }
    for dep_info in artifacts.library_dep_info {
        sources.extend(source_files(&dep_info, &workspace, &checkout, &target_dir)?);
    }
    Ok(Built {
        executable,
        sources,
        package_directory,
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
    let mut matching = package.targets.iter().filter(|target| match kind.name() {
        Some(name) => target.name == name && target.kind.iter().any(|v| v == kind.cargo_kind()),
        None => target.is_library(),
    });
    match (matching.next(), matching.next()) {
        (Some(target), None) if kind.is_test() || target.crate_types.iter().any(|v| v == "bin") => {
            Ok(target)
        }
        _ => Err(format!(
            "expected one executable Cargo {} target {:?} in package {:?}",
            kind.cargo_kind(),
            kind.name().unwrap_or("lib"),
            package.name
        )
        .into()),
    }
}

enum Stage<'a> {
    Metadata,
    Build {
        workspace: &'a Path,
        operation: &'static str,
    },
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
        Stage::Build { operation, .. } => operation,
    };
    command
        .stdin(Stdio::null())
        .stdout(File::create(stdout)?)
        .stderr(File::create(stderr)?);
    match process::run(command, timeout) {
        Ok(Completion::Exited(status)) if status.success() => Ok(()),
        Ok(Completion::Exited(status)) => {
            if let Stage::Build {
                workspace,
                operation,
            } = stage
                && status.code() == Some(101)
            {
                return Err(Box::new(BuildFailed {
                    stdout: stdout.to_path_buf(),
                    stderr: stderr.to_path_buf(),
                    workspace: workspace.to_path_buf(),
                    operation,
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

fn artifacts(
    output: impl BufRead,
    package: &Package,
    target: &CargoTarget,
    kind: &Kind<'_>,
) -> Result<Artifacts, Failure> {
    let mut paths = BTreeSet::new();
    let mut library_dep_info = BTreeSet::new();
    for line in output.split(b'\n') {
        let line = line?;
        // A proc macro or compiler wrapper may write user output between Cargo messages.
        if let Ok(message) = serde_json::from_slice::<serde_json::Value>(&line)
            && message["reason"] == "compiler-artifact"
        {
            let artifact: Artifact = serde_json::from_value(message)?;
            if artifact.package_id != package.id || artifact.manifest_path != package.manifest_path
            {
                continue;
            }
            if artifact.target == *target && artifact.profile.test == kind.is_test() {
                if let Some(path) = artifact.executable {
                    paths.insert(path);
                }
            } else if matches!(kind, Kind::IntegrationTest(_))
                && !artifact.profile.test
                && artifact.target.is_library()
                && package.targets.contains(&artifact.target)
            {
                library_dep_info.insert(library_dep_file(&artifact)?);
            }
        }
    }
    if paths.len() == 1 {
        return Ok(Artifacts {
            executable: paths.pop_first().expect("one executable was found"),
            library_dep_info,
        });
    }
    Err(format!(
        "expected one executable compiler artifact for {} in package {}, found {}",
        target.name,
        package.name,
        paths.len()
    )
    .into())
}

fn library_dep_file(artifact: &Artifact) -> Result<PathBuf, Failure> {
    let name = artifact.target.name.replace('-', "_");
    let has_crate_name = |stem: &str| {
        stem == name
            || stem
                .strip_prefix(&name)
                .is_some_and(|rest| rest.starts_with('-'))
    };
    let mut candidates = BTreeSet::new();
    for filename in &artifact.filenames {
        let Some(stem) = filename.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let crate_stem = stem
            .strip_prefix("lib")
            .filter(|stem| has_crate_name(stem))
            .unwrap_or(stem);
        if has_crate_name(crate_stem) {
            candidates.insert(filename.with_file_name(format!("{crate_stem}.d")));
        }
    }
    if candidates.len() == 1 {
        return Ok(candidates
            .pop_first()
            .expect("one library dep-info was found"));
    }
    Err(format!(
        "expected one dep-info location for Cargo library artifact {}, found {}",
        artifact.target.name,
        candidates.len()
    )
    .into())
}

fn source_files(
    dep_info: &Path,
    source_base: &Path,
    checkout: &Path,
    target_dir: &Path,
) -> Result<BTreeSet<PathBuf>, Failure> {
    let canonical_dep_info = dep_info
        .canonicalize()
        .map_err(|error| format!("resolve Cargo dep-info {}: {error}", dep_info.display()))?;
    inside(target_dir, &canonical_dep_info, "Cargo dep-info")?;
    let text = fs::read_to_string(&canonical_dep_info)
        .map_err(|error| format!("read Cargo dep-info {}: {error}", dep_info.display()))?;
    let mut sources = BTreeSet::new();
    for path in dependencies(&text)? {
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let path = source_base.join(path);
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

    #[test]
    fn cargo_profiles_keep_the_selected_harness_and_its_package_sources() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("nested workspace");
        for dir in ["app/src", "app/tests", "helper/src", "helper/tests"] {
            fs::create_dir_all(workspace.join(dir)).unwrap();
        }
        for (path, content) in [
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"app\", \"helper\"]\nresolver = \"3\"\n",
            ),
            (
                "app/Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                [dependencies]\nhelper = { path = \"../helper\" }\n",
            ),
            (
                "helper/Cargo.toml",
                "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "app/src/lib.rs",
                "mod production; pub use production::value;\n\
                #[cfg(test)] mod unit_only;",
            ),
            (
                "app/src/production.rs",
                "pub fn value() -> u32 { helper::value() }",
            ),
            (
                "app/src/unit_only.rs",
                "#[test] fn only_unit() { assert_eq!(crate::value(), 7); }",
            ),
            (
                "app/tests/check.rs",
                "#[test] fn only_integration() { assert_eq!(app::value(), 7); }",
            ),
            ("helper/src/lib.rs", "pub fn value() -> u32 { 7 }"),
            ("helper/tests/check.rs", "#[test] fn wrong_package() {}"),
        ] {
            fs::write(workspace.join(path), content).unwrap();
        }
        let lock = Command::new("cargo")
            .current_dir(&workspace)
            .args(["generate-lockfile", "--offline"])
            .output()
            .unwrap();
        assert!(lock.status.success(), "{:?}", lock);

        for (kind, name, expected) in [
            (
                Kind::LibTest,
                "unit_only::only_unit",
                vec![
                    "app/src/lib.rs",
                    "app/src/production.rs",
                    "app/src/unit_only.rs",
                ],
            ),
            (
                Kind::IntegrationTest("check"),
                "only_integration",
                vec![
                    "app/src/lib.rs",
                    "app/src/production.rs",
                    "app/tests/check.rs",
                ],
            ),
        ] {
            let logs = tempfile::tempdir_in(temp.path()).unwrap();
            let target = Target {
                package: "app",
                kind,
                features: &[],
                all_features: false,
                no_default_features: false,
            };
            let built = build(
                &target,
                temp.path(),
                &workspace.join("app"),
                &temp.path().join("target"),
                logs.path(),
                Some(Duration::from_secs(30)),
            )
            .unwrap();
            assert_eq!(built.package_directory, Path::new("nested workspace/app"));
            assert_eq!(
                built.sources,
                expected
                    .into_iter()
                    .map(|source| Path::new("nested workspace").join(source))
                    .collect()
            );
            let result = Command::new(&built.executable)
                .args(["--exact", name])
                .output()
                .unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{:?}",
                result,
            );
        }
    }
}
