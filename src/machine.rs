use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    error::Error,
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use tenkei::process::{Completion, run};

type Failure = Box<dyn Error>;
const SUCCESS: &str = "TENKEI_EXIT=0";
const QEMU: &str = "qemu-system-x86_64";
pub const USAGE: &str = "tenkei io record <new-dir> --kernel FILE --initrd FILE [--disk RAW] [--network] [--memory-mib N] [--append ARGS] [--expect LINE] [--timeout-ms N]\ntenkei io replay <dir> [--timeout-ms N]";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    version: u32,
    emulator: String,
    #[serde(default = "default_memory")]
    memory_mib: u32,
    append: String,
    expect: String,
    network: bool,
    disk: bool,
    sha256: BTreeMap<String, String>,
}

fn default_memory() -> u32 {
    256
}

fn version() -> Result<String, Failure> {
    let result = Command::new(QEMU).arg("--version").output()?;
    if !result.status.success() {
        return Err("could not identify QEMU".into());
    }
    Ok(String::from_utf8(result.stdout)?
        .lines()
        .next()
        .ok_or("missing QEMU version")?
        .into())
}

fn hashes(dir: &Path, disk: bool) -> Result<BTreeMap<String, String>, Failure> {
    let mut entries = BTreeMap::new();
    for name in ["kernel", "initrd", "events.bin", "console.bin"]
        .into_iter()
        .chain(disk.then_some("disk.raw"))
    {
        let path = dir.join(name);
        if !path.symlink_metadata()?.is_file() {
            return Err(format!("expected ordinary file: {name}").into());
        }
        let mut hash = Sha256::new();
        if io::copy(&mut File::open(path)?, &mut hash)? == 0 {
            return Err(format!("empty recording input: {name}").into());
        }
        entries.insert(name.into(), format!("{:x}", hash.finalize()));
    }
    Ok(entries)
}

fn boot(dir: &Path, config: &Recording, replay: bool, timeout: Duration) -> Result<(), Failure> {
    let mut command = Command::new(QEMU);
    let mode = if replay { "replay" } else { "record" };
    command.current_dir(dir).stdin(Stdio::null()).args([
        "-accel",
        "tcg,thread=single",
        "-machine",
        "pc",
        "-m",
        &config.memory_mib.to_string(),
        "-smp",
        "1",
        "-nodefaults",
        "-no-reboot",
        "-display",
        "none",
        "-serial",
        "file:console.bin",
        "-kernel",
        "kernel",
        "-initrd",
        "initrd",
        "-append",
        &config.append,
        "-icount",
        &format!("shift=3,rr={mode},rrfile=events.bin"),
    ]);
    if config.disk {
        command.args([
            "-drive",
            "file=disk.raw,format=raw,if=none,id=base,snapshot=on",
            "-drive",
            "driver=blkreplay,if=none,image=base,id=drive0",
            "-device",
            "virtio-blk-pci,drive=drive0",
        ]);
    }
    if config.network {
        command.args([
            "-netdev",
            if replay {
                "user,id=n,restrict=on"
            } else {
                "user,id=n"
            },
            "-device",
            "e1000,netdev=n",
            "-object",
            "filter-replay,id=replay,netdev=n",
        ]);
    } else {
        command.args(["-net", "none"]);
    }
    match run(&mut command, Some(timeout))? {
        Completion::Exited(status) if status.success() => (),
        Completion::Exited(status) => return Err(format!("QEMU {mode} failed: {status}").into()),
        Completion::TimedOut => return Err(format!("QEMU {mode} timed out").into()),
    }
    let console = BufReader::new(File::open(dir.join("console.bin"))?);
    check_console(console, &config.expect)
}

fn check_console(console: impl BufRead, expected: &str) -> Result<(), Failure> {
    let mut matched = false;
    for line in console.split(b'\n') {
        let line = line?;
        let value = line.strip_suffix(b"\r").unwrap_or(&line);
        if expected == SUCCESS && value.starts_with(b"TENKEI_EXIT=") {
            matched = value == SUCCESS.as_bytes();
        } else if value == expected.as_bytes() {
            return Ok(());
        }
    }
    if matched {
        Ok(())
    } else {
        Err(format!("guest did not report {expected:?}").into())
    }
}

pub fn execute(args: &[String]) -> Result<(), Failure> {
    let [mode, directory, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let dir = Path::new(directory);
    let replay = mode == "replay";
    if !replay && mode != "record" {
        return Err(USAGE.into());
    }
    let mut input = BTreeMap::new();
    let mut iter = options.iter();
    let mut timeout = 300_000;
    let mut append = "console=ttyS0 quiet nokaslr panic=1".to_owned();
    let mut expect = SUCCESS.to_owned();
    let mut network = false;
    let mut memory_mib = default_memory();
    while let Some(flag) = iter.next() {
        let mut value = || iter.next().filter(|v| !v.is_empty()).ok_or(USAGE);
        match flag.as_str() {
            "--timeout-ms" => timeout = value()?.parse()?,
            _ if replay => return Err(USAGE.into()),
            "--network" => network = true,
            "--memory-mib" => memory_mib = value()?.parse()?,
            "--append" => append = value()?.clone(),
            "--expect" => expect = value()?.clone(),
            "--kernel" | "--initrd" | "--disk" => {
                let name = if flag == "--disk" {
                    "disk.raw"
                } else {
                    &flag[2..]
                };
                if input.insert(name, value()?).is_some() {
                    return Err(USAGE.into());
                }
            }
            _ => return Err(USAGE.into()),
        }
    }
    if timeout == 0 || memory_mib == 0 {
        return Err(USAGE.into());
    }
    let timeout = Duration::from_millis(timeout);
    if replay {
        let config: Recording = serde_json::from_reader(File::open(dir.join("manifest.json"))?)?;
        if config.memory_mib == 0 {
            return Err("invalid guest memory size".into());
        }
        if config.version != 1 || config.emulator != version()? {
            return Err("recording format or QEMU version differs".into());
        }
        if hashes(dir, config.disk)? != config.sha256 {
            return Err("recording digest mismatch".into());
        }
        let work = tempfile::tempdir()?;
        for name in config.sha256.keys().filter(|k| *k != "console.bin") {
            fs::copy(dir.join(name), work.path().join(name))?;
        }
        boot(work.path(), &config, true, timeout)?;
        if hashes(work.path(), config.disk)? != config.sha256 {
            return Err("replay did not reproduce the recorded bytes".into());
        }
    } else {
        if !input.contains_key("kernel") || !input.contains_key("initrd") {
            return Err(USAGE.into());
        }
        let mut config = Recording {
            version: 1,
            emulator: version()?,
            memory_mib,
            append,
            expect,
            network,
            disk: input.contains_key("disk.raw"),
            sha256: BTreeMap::new(),
        };
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
        for (name, path) in input {
            if !Path::new(path).is_file() {
                return Err(format!("expected file: {path}").into());
            }
            fs::copy(path, dir.join(name))?;
        }
        boot(dir, &config, false, timeout)?;
        config.sha256 = hashes(dir, config.disk)?;
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&config)?,
        )?;
    }
    println!("I/O {mode} passed: {}", dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_guest_exit_overrides_application_output() {
        assert!(check_console(&b"TENKEI_EXIT=0\r\nTENKEI_EXIT=7\r\n"[..], SUCCESS).is_err());
        assert!(check_console(&b"TENKEI_EXIT=7\nTENKEI_EXIT=0\r\npower off"[..], SUCCESS).is_ok());
        assert!(check_console(&b"custom\nshutdown\n"[..], "custom").is_ok());
        assert!(check_console(&b"missing\n"[..], SUCCESS).is_err());
    }
}
