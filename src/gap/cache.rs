use std::{
    collections::BTreeSet,
    env,
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Options, Report, ResolvedOwnership, read_json};

type Failure = Box<dyn Error>;

pub(super) struct Cache {
    entry: PathBuf,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    report_dir: PathBuf,
    digest: String,
}

impl Cache {
    pub(super) fn open(
        options: &Options,
        resolved: &ResolvedOwnership,
    ) -> Result<Option<Self>, Failure> {
        let Some(dir) = &options.cache else {
            return Ok(None);
        };
        fs::create_dir_all(dir)?;
        let entry = dir.join(format!("{}.json", input_digest(options, Some(resolved))?));
        Ok(Some(Self { entry }))
    }

    pub(super) fn load(&self, options: &Options, resolved: &ResolvedOwnership) -> Option<Report> {
        if self.quarantined().ok()? {
            return None;
        }
        let entry: Entry = read_json(&self.entry).ok()?;
        if !entry.report_dir.is_absolute()
            || entry.report_dir.file_name()? != "mutants.out"
            || entry.digest != artifact_digest(&entry.report_dir).ok()?
        {
            return None;
        }
        let report = Report::read(entry.report_dir, resolved, options.law.clone(), None).ok()?;
        (report.cacheable() && !self.quarantined().ok()?).then_some(report)
    }

    pub(super) fn inputs_unchanged(
        &self,
        options: &Options,
        resolved: &ResolvedOwnership,
    ) -> Result<bool, Failure> {
        let after = format!("{}.json", input_digest(options, Some(resolved))?);
        Ok(self
            .entry
            .file_name()
            .is_some_and(|name| name == after.as_str()))
    }

    pub(super) fn quarantined(&self) -> io::Result<bool> {
        match fs::symlink_metadata(self.quarantine_path()) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn quarantine(&self, previous: &Path, fresh: &Path) -> Result<(), Failure> {
        let marker = self.quarantine_path();
        let evidence = serde_json::json!({
            "cached_report_dir": previous,
            "audit_report_dir": fresh,
        });
        publish(&marker, &evidence)
    }

    fn quarantine_path(&self) -> PathBuf {
        self.entry.with_extension("quarantine")
    }

    pub(super) fn store(
        &self,
        options: &Options,
        resolved: &ResolvedOwnership,
        report: &Report,
    ) -> Result<(), Failure> {
        if !report.cacheable() || self.quarantined()? {
            return Ok(());
        }
        if !self.inputs_unchanged(options, resolved)? {
            eprintln!("gap inputs changed during execution; skipping evidence cache write");
            return Ok(());
        }
        let entry = Entry {
            digest: artifact_digest(&report.report_dir)?,
            report_dir: report.report_dir.clone(),
        };
        publish(&self.entry, &entry)
    }
}

pub(super) fn publish(path: &Path, value: &impl Serialize) -> Result<(), Failure> {
    let parent = path
        .parent()
        .ok_or("cache entry needs a parent directory")?;
    let mut pending = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(pending.as_file_mut(), value)?;
    pending.as_file_mut().flush()?;
    pending.as_file().sync_all()?;
    pending.persist(path)?;
    Ok(())
}

fn artifact_digest(dir: &Path) -> Result<String, Failure> {
    let mut digest = Sha256::new();
    hash_path(&mut digest, dir)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub(super) fn input_digest(
    options: &Options,
    resolved: Option<&ResolvedOwnership>,
) -> Result<String, Failure> {
    let mut digest = Sha256::new();
    frame(
        &mut digest,
        if options.mutant_cache {
            b"tenkei-gap-mutants-v1"
        } else {
            b"tenkei-gap-cache-v1"
        },
    );
    let cwd = env::current_dir()?.canonicalize()?;
    frame(&mut digest, cwd.as_os_str().as_encoded_bytes());
    frame(
        &mut digest,
        &serde_json::to_vec(&(
            &options.timeouts,
            &options.features,
            &options.package,
            &options.campaign_seed,
        ))?,
    );
    if !options.mutant_cache {
        frame(
            &mut digest,
            &serde_json::to_vec(&(
                &options.ownership,
                &options.law,
                resolved.map(ResolvedOwnership::selection),
            ))?,
        );
    }
    hash_path(&mut digest, &env::current_exe()?.canonicalize()?)?;

    let root = git_root(&cwd)?;
    frame(&mut digest, root.as_os_str().as_encoded_bytes());
    let lockfile = cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(&root))
        .map(|dir| dir.join("Cargo.lock"))
        .find(|path| path.is_file())
        .ok_or("gap cache requires a Cargo.lock in the checkout")?;
    hash_path(&mut digest, &lockfile)?;
    let checkout = output(
        &root,
        "git",
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let paths = checkout
        .split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
        .map(std::str::from_utf8)
        .collect::<Result<BTreeSet<_>, _>>()?;
    for path in paths {
        let path = root.join(path);
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            return Err(format!(
                "gap cache cannot fingerprint a Git submodule: {}",
                path.display()
            )
            .into());
        }
        hash_optional(&mut digest, &path)?;
    }
    frame(
        &mut digest,
        &output(
            &root,
            "git",
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "--untracked-files=no",
            ],
        )?,
    );

    frame(
        &mut digest,
        &output(&root, "git", &["ls-files", "--stage", "-z"])?,
    );
    let mut variables: Vec<_> = env::vars_os().collect();
    variables.sort_unstable();
    for (key, value) in variables {
        frame(&mut digest, key.as_encoded_bytes());
        frame(&mut digest, value.as_encoded_bytes());
    }
    for (tool, args) in [
        ("cargo", &["--version", "--verbose"][..]),
        ("cargo", &["mutants", "--version"][..]),
        ("rustc", &["--version", "--verbose"][..]),
    ] {
        frame(&mut digest, tool.as_bytes());
        frame(&mut digest, &output(&cwd, tool, args)?);
    }
    if let Some(path) = env::var_os("PATH") {
        for tool in ["cargo", "cargo-mutants", "rustc"] {
            if let Some(binary) = env::split_paths(&path)
                .map(|dir| dir.join(format!("{tool}{}", env::consts::EXE_SUFFIX)))
                .find(|candidate| candidate.is_file())
            {
                frame(&mut digest, tool.as_bytes());
                hash_path(&mut digest, &binary.canonicalize()?)?;
            }
        }
    }

    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".cargo")));
    if let Some(home) = cargo_home {
        for name in ["config", "config.toml"] {
            hash_optional(&mut digest, &home.join(name))?;
        }
    }
    for dir in cwd.ancestors() {
        for name in [
            ".cargo/config",
            ".cargo/config.toml",
            "rust-toolchain",
            "rust-toolchain.toml",
        ] {
            hash_optional(&mut digest, &dir.join(name))?;
        }
    }
    for path in &options.cache_inputs {
        hash_path(&mut digest, path)?;
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn output(dir: &Path, tool: &str, args: &[&str]) -> Result<Vec<u8>, Failure> {
    let output = Command::new(tool).args(args).current_dir(dir).output()?;
    if !output.status.success() {
        return Err(format!(
            "gap cache fingerprint requires successful {tool} {}",
            args.join(" ")
        )
        .into());
    }
    Ok(output.stdout)
}

fn git_root(cwd: &Path) -> Result<PathBuf, Failure> {
    let bytes = output(cwd, "git", &["rev-parse", "--show-toplevel"])?;
    Ok(
        PathBuf::from(std::str::from_utf8(&bytes)?.trim_end_matches(['\r', '\n']))
            .canonicalize()?,
    )
}

pub(super) fn frame(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn hash_optional(digest: &mut Sha256, path: &Path) -> Result<(), Failure> {
    match fs::symlink_metadata(path) {
        Ok(_) => hash_path(digest, path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            frame(digest, b"missing");
            frame(digest, path.as_os_str().as_encoded_bytes());
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn hash_path(digest: &mut Sha256, path: &Path) -> Result<(), Failure> {
    let metadata = fs::symlink_metadata(path)?;
    frame(digest, path.as_os_str().as_encoded_bytes());
    if metadata.is_file() {
        frame(digest, b"file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            frame(digest, &metadata.permissions().mode().to_le_bytes());
        }
        let mut file = fs::File::open(path)?;
        let mut content = Sha256::new();
        io::copy(&mut file, &mut content)?;
        frame(digest, &content.finalize());
    } else if metadata.is_dir() {
        frame(digest, b"directory");
        let mut children = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        children.sort_unstable_by_key(|child| child.file_name());
        for child in children {
            hash_path(digest, &child.path())?;
        }
        frame(digest, b"end directory");
    } else {
        return Err(format!("gap cache cannot fingerprint {}", path.display()).into());
    }
    Ok(())
}
