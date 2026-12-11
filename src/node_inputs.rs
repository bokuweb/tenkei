use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write as _},
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const CAPTURE_ENV: &str = "TENKEI_ORACLE_NODE_INPUTS_FILE";
pub(crate) const JOURNAL: &str = "node-inputs.ndjson";
const MAX_RECORD_BYTES: u64 = 256 * 1024;

pub(crate) struct Preload {
    flag: String,
}

impl Preload {
    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        let path = fs::canonicalize(path)?;
        if !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Node input preload must be a regular file",
            ));
        }
        let absolute = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Node input preload path must be UTF-8",
            )
        })?;
        Ok(Self {
            flag: format!("--import={}", file_url(absolute)),
        })
    }

    pub(crate) fn configure(&self, command: &mut Command, journal: &Path) -> io::Result<()> {
        File::create_new(journal)?;
        let mut options = env::var_os("NODE_OPTIONS").unwrap_or_default();
        if !options.is_empty() {
            options.push(" ");
        }
        options.push(&self.flag);
        command
            .env("NODE_OPTIONS", options)
            .env(CAPTURE_ENV, journal);
        Ok(())
    }
}

fn file_url(absolute: &str) -> String {
    use std::fmt::Write;
    #[cfg(windows)]
    let absolute = {
        let normalized = absolute.replace('\\', "/");
        if let Some(unc) = normalized.strip_prefix("//?/UNC/") {
            format!("//{unc}")
        } else if let Some(drive) = normalized.strip_prefix("//?/") {
            format!("/{drive}")
        } else if normalized.starts_with("//") {
            normalized
        } else {
            format!("/{normalized}")
        }
    };
    #[cfg(windows)]
    let absolute = &absolute;
    let mut url = if cfg!(windows) && absolute.starts_with("//") {
        String::from("file:")
    } else {
        String::from("file://")
    };
    for byte in absolute.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:-._~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    url
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Stable,
    Changed,
    Incomplete,
}

#[derive(Serialize)]
pub(crate) struct Report {
    status: Status,
    tracked: usize,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    changes: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Report {
    fn unavailable(error: impl ToString) -> Self {
        Self {
            status: Status::Incomplete,
            tracked: 0,
            changes: BTreeSet::new(),
            error: Some(error.to_string()),
        }
    }

    pub(crate) fn print(&self) -> io::Result<u8> {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer(&mut stdout, self)?;
        writeln!(stdout)?;
        Ok(match self.status {
            Status::Stable => 0,
            Status::Changed => 1,
            Status::Incomplete => 2,
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    Begin {
        pid: u32,
        thread: u64,
    },
    End {
        pid: u32,
        thread: u64,
    },
    Read {
        pid: u32,
        thread: u64,
        path: String,
        digest: String,
    },
    Write {
        pid: u32,
        thread: u64,
        path: String,
    },
    Incomplete {
        pid: u32,
        thread: u64,
    },
}

#[derive(Default)]
struct Inputs {
    producers: BTreeMap<(u32, u64), bool>,
    written: BTreeSet<String>,
    reads: BTreeMap<String, String>,
    changes: BTreeSet<String>,
    error: Option<String>,
}

impl Inputs {
    fn observe(&mut self, record: Record) -> Result<(), &'static str> {
        let (pid, thread) = match &record {
            Record::Begin { pid, thread }
            | Record::End { pid, thread }
            | Record::Read { pid, thread, .. }
            | Record::Write { pid, thread, .. }
            | Record::Incomplete { pid, thread } => (*pid, *thread),
        };
        if pid == 0 {
            return Err("invalid Node input producer");
        }
        if matches!(record, Record::Begin { .. }) {
            if self.producers.insert((pid, thread), true).is_some() {
                return Err("duplicate Node input begin record");
            }
            return Ok(());
        }
        let Some(active @ true) = self.producers.get_mut(&(pid, thread)) else {
            return Err("Node input record has no active producer");
        };
        match record {
            Record::End { .. } => *active = false,
            Record::Incomplete { .. } => {
                self.error
                    .get_or_insert_with(|| "an input could not be recorded".into());
            }
            Record::Read { path, digest, .. } => {
                validate_path(&path)?;
                if !valid_digest(&digest) {
                    return Err("invalid Node input digest");
                }
                if !self.written.contains(&path) {
                    match self.reads.entry(path) {
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(digest);
                        }
                        std::collections::btree_map::Entry::Occupied(entry) => {
                            if entry.get() != &digest {
                                self.changes.insert(entry.key().clone());
                            }
                        }
                    }
                }
            }
            Record::Write { path, .. } => {
                validate_path(&path)?;
                self.written.insert(path);
            }
            Record::Begin { .. } => unreachable!(),
        }
        Ok(())
    }

    fn report(mut self) -> Report {
        if self.producers.is_empty() {
            self.error
                .get_or_insert_with(|| "no Node input producers recorded".into());
        } else if self.producers.values().any(|active| *active) {
            self.error
                .get_or_insert_with(|| "a Node input producer did not finish".into());
        }
        for (path, expected) in &self.reads {
            match fingerprint(Path::new(path)) {
                Ok(observed) if observed == *expected => {}
                Ok(_) => {
                    self.changes.insert(path.clone());
                }
                Err(error) => {
                    self.error
                        .get_or_insert_with(|| format!("could not recheck {path:?}: {error}"));
                }
            }
        }
        Report {
            status: if self.error.is_some() {
                Status::Incomplete
            } else if self.changes.is_empty() {
                Status::Stable
            } else {
                Status::Changed
            },
            tracked: self.reads.len(),
            changes: self.changes,
            error: self.error,
        }
    }
}

fn validate_path(path: &str) -> Result<(), &'static str> {
    if Path::new(path).is_absolute() && !path.contains('\0') {
        Ok(())
    } else {
        Err("Node input path must be absolute")
    }
}

fn valid_digest(digest: &str) -> bool {
    digest == "missing"
        || (digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
}

fn regular_file(path: &Path, allow_symlink: bool) -> io::Result<File> {
    fn not_regular() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "expected a regular file")
    }
    let metadata = if allow_symlink {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    }?;
    if !metadata.is_file() {
        return Err(not_regular());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let symlink_flag = if allow_symlink { 0 } else { libc::O_NOFOLLOW };
        options.custom_flags(libc::O_NONBLOCK | symlink_flag);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(not_regular());
    }
    Ok(file)
}

fn fingerprint(path: &Path) -> io::Result<String> {
    let file = match regular_file(path, true) {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok("missing".into());
        }
        Err(error) => return Err(error),
    };
    let mut digest = Sha256::new();
    let before = file.metadata()?;
    let length = before.len();
    let read = io::copy(&mut (&file).take(length.saturating_add(1)), &mut digest)?;
    let after = file.metadata()?;
    if read != length || after.len() != length || before.modified().ok() != after.modified().ok() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "input changed while hashing",
        ));
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn lost_path(journal: &Path) -> PathBuf {
    let mut lost = OsString::from(journal);
    lost.push(".lost");
    lost.into()
}

pub(crate) fn check(journal: &Path) -> Report {
    match read(journal) {
        Ok(inputs) => inputs.report(),
        Err(error) => Report::unavailable(error),
    }
}

fn check_loss(journal: &Path) -> io::Result<()> {
    match fs::symlink_metadata(lost_path(journal)) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Node input journal lost records",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn read(journal: &Path) -> Result<Inputs, Box<dyn std::error::Error>> {
    check_loss(journal)?;
    let file = regular_file(journal, false)?;
    let length = file.metadata()?.len();
    let mut reader = BufReader::new(file.take(length));
    let mut inputs = Inputs::default();
    let mut line = Vec::new();
    while (&mut reader)
        .take(MAX_RECORD_BYTES + 1)
        .read_until(b'\n', &mut line)?
        != 0
    {
        if line.len() as u64 > MAX_RECORD_BYTES || !line.ends_with(b"\n") {
            return Err("incomplete or oversized Node input journal record".into());
        }
        inputs.observe(serde_json::from_slice(&line)?)?;
        line.clear();
    }
    if reader.get_ref().get_ref().metadata()?.len() != length {
        return Err("Node input journal changed while reading".into());
    }
    check_loss(journal)?;
    Ok(inputs)
}
