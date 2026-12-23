use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tenkei::{
    process::{Completion, run as execute},
    registry::{Law, Registry},
};

type Failure = Box<dyn Error>;

#[derive(Deserialize)]
struct Registration {
    package: String,
    test: String,
    law: Law,
}

pub fn checked(cmd: &mut Command) -> Result<(), Failure> {
    let Completion::Exited(status) = execute(cmd, Some(Duration::from_secs(600)))? else {
        return Err(format!("{cmd:?} timed out").into());
    };
    if !status.success() {
        return Err(format!("{cmd:?} exited with {status}").into());
    }
    Ok(())
}

fn coverage(dir: &Path, binary: &Path, out: &Path) -> Result<(), Failure> {
    let rustc = Command::new("rustc")
        .args(["--print", "target-libdir"])
        .output()?;
    if !rustc.status.success() {
        return Err("cannot find the active rustc toolchain".into());
    }
    let tools = PathBuf::from(String::from_utf8(rustc.stdout)?.trim()).with_file_name("bin");
    let profile = dir.join("merged.profdata");
    let mut merge = Command::new(tools.join("llvm-profdata"));
    merge.args(["merge", "-sparse", "-o"]).arg(&profile);
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "profraw") {
            merge.arg(path);
        }
    }
    checked(&mut merge)?;
    checked(
        Command::new(tools.join("llvm-cov"))
            .args(["export", "-format=lcov", "-instr-profile"])
            .arg(profile)
            .arg(binary)
            .stdout(fs::File::create(out.join("coverage.lcov"))?),
    )
}

/// A Cargo command that compiles the selected test target and logs its artifacts.
pub fn test_build(selection: &[&str], log: &Path) -> Result<Command, Failure> {
    let mut cargo = Command::new("cargo");
    cargo
        .args([
            "test",
            "--no-run",
            "--locked",
            "--message-format=json-render-diagnostics",
        ])
        .args(selection)
        .stdout(fs::File::create(log)?);
    Ok(cargo)
}

pub struct TestBinary {
    pub executable: PathBuf,
    pub package_root: PathBuf,
}

/// Cargo can also build a bin target's normal executable, so match the test profile.
pub fn test_binary(log: &Path) -> Result<TestBinary, Failure> {
    let mut binaries = Vec::new();
    for line in fs::read_to_string(log)?.lines() {
        let msg: Value = serde_json::from_str(line)?;
        if msg["reason"] == "compiler-artifact"
            && msg["profile"]["test"] == true
            && let Some(path) = msg["executable"].as_str()
        {
            let manifest = msg["manifest_path"].as_str().map(Path::new);
            binaries.push(TestBinary {
                executable: PathBuf::from(path),
                package_root: manifest
                    .and_then(Path::parent)
                    .ok_or("Cargo reported a test executable without its manifest")?
                    .to_path_buf(),
            });
        }
    }
    match binaries.len() {
        1 => Ok(binaries.remove(0)),
        count => {
            let found: String = binaries
                .iter()
                .map(|binary| format!("\n  {}", binary.executable.display()))
                .collect();
            Err(format!(
                "expected one test executable, found {count}; run from a single Cargo package with one test target{found}"
            )
            .into())
        }
    }
}

pub fn run(args: &[String]) -> Result<(), Failure> {
    let usage = "tenkei collect <new-dir> (--lib | --test NAME) [--exact TEST] [--coverage] [--io]";
    let mut args = args.iter();
    let output = Path::new(args.next().ok_or(usage)?);
    let target = match args.next().map(String::as_str) {
        Some("--lib") => None,
        Some("--test") => Some(args.next().ok_or(usage)?),
        _ => return Err(usage.into()),
    };
    let (mut exact, mut cover, mut io) = (None, false, false);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--exact" if exact.is_none() => exact = Some(args.next().ok_or(usage)?),
            "--coverage" if !cover => cover = true,
            "--io" if !io && cfg!(target_os = "linux") => io = true,
            _ => return Err(usage.into()),
        }
    }
    if output.try_exists()? {
        return Err("output already exists".into());
    }
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let records = dir.join("laws");
    fs::create_dir(&records)?;
    let build = dir.join("build.jsonl");
    let selection = match target {
        Some(name) => vec!["--test", name],
        None => vec!["--lib"],
    };
    let mut cargo = test_build(&selection, &build)?;
    if cover {
        cargo.arg("--target-dir").arg(dir.join("instrumented"));
        let mut flags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_else(|_| {
            env::var("RUSTFLAGS")
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("\x1f")
        });
        if !flags.is_empty() {
            flags.push('\x1f');
        }
        flags.push_str("-Cinstrument-coverage");
        cargo
            .env("CARGO_ENCODED_RUSTFLAGS", flags)
            .env("LLVM_PROFILE_FILE", dir.join("build-%p-%m.profraw.tmp"));
    }
    checked(&mut cargo)?;
    let binary = &test_binary(&build)?.executable;
    let mut run = if io {
        let mut cmd = Command::new("strace");
        cmd.args(["-f", "-c", "-e", "trace=%file,%network", "-o"])
            .arg(dir.join("io.txt"))
            .arg(binary);
        cmd
    } else {
        Command::new(binary)
    };
    if let Some(name) = exact {
        run.args(["--exact", name]);
    }
    run.env("TENKEI_REGISTRATION_DIR", &records)
        .stdout(Stdio::inherit());
    if cover {
        run.env("LLVM_PROFILE_FILE", dir.join("test-%p-%m.profraw"));
    }
    checked(&mut run)?;
    let mut registry = Registry::default();
    let mut bindings = Vec::new();
    for file in fs::read_dir(records)? {
        let r: Registration = serde_json::from_slice(&fs::read(file?.path())?)?;
        bindings.push(json!({"law":r.law.id, "test":r.test, "package":r.package, "target":target}));
        registry.register(r.law)?;
    }
    if bindings.is_empty() {
        return Err("no oracle_test! registrations ran".into());
    }
    bindings.sort_by(|a, b| a["law"].as_str().cmp(&b["law"].as_str()));
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent)?;
    let out = staging.path();
    if cover {
        coverage(&dir, binary, out)?;
    }
    if io {
        fs::copy(dir.join("io.txt"), out.join("io.txt"))?;
    }
    fs::write(out.join("laws.json"), serde_json::to_vec_pretty(&registry)?)?;
    fs::write(
        out.join("tests.json"),
        serde_json::to_vec_pretty(&json!({"bindings":bindings}))?,
    )?;
    fs::create_dir(output)?;
    for entry in fs::read_dir(out)? {
        let entry = entry?;
        fs::rename(entry.path(), output.join(entry.file_name()))?;
    }
    Ok(())
}
