use std::{
    cell::RefCell,
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(unix)]
use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempDir};

use super::{CALL_PLAN, CAPTURE, PROGRESS_PLAN, STDERR, STDOUT};
use crate::node_inputs::{self, JOURNAL};

const VERSION: &[u8] = b"tenkei-runtime-gap-pack-v1\0";
const ABSENT: u64 = u64::MAX;
const ARTIFACTS: &[(&str, bool)] = &[
    (CAPTURE, true),
    (JOURNAL, true),
    (STDOUT, true),
    (STDERR, true),
    (CALL_PLAN, false),
    (PROGRESS_PLAN, false),
];

pub(super) struct Cache {
    root: PathBuf,
    command: Vec<String>,
    preload: PathBuf,
    timeout: Duration,
    identity: [u8; 32],
    fingerprints: RefCell<Fingerprints>,
}

#[derive(Clone, Copy)]
pub(super) struct Receipt {
    pub(super) pid: u32,
    pub(super) exit_code: i32,
}

impl Cache {
    pub(super) fn open(
        root: &Path,
        command: &[String],
        preload: &Path,
        timeout: Duration,
    ) -> io::Result<Self> {
        let mut fingerprints = Fingerprints::default();
        let identity = identity(command, preload, timeout, &mut fingerprints)?;
        fs::create_dir_all(root)?;
        Ok(Self {
            root: fs::canonicalize(root)?,
            command: command.to_vec(),
            preload: preload.to_path_buf(),
            timeout,
            identity,
            fingerprints: RefCell::new(fingerprints),
        })
    }

    fn unchanged(&self) -> io::Result<bool> {
        Ok(identity(
            &self.command,
            &self.preload,
            self.timeout,
            &mut self.fingerprints.borrow_mut(),
        )? == self.identity)
    }

    fn key(&self, lane: &str, active: Option<&str>, plan: &[u8]) -> String {
        let mut digest = Sha256::new();
        digest.update(self.identity);
        field(&mut digest, lane.as_bytes());
        optional(&mut digest, active.map(str::as_bytes));
        field(&mut digest, plan);
        format!("{:x}", digest.finalize())
    }

    pub(super) fn audit_inputs_current(&self, staged: &Path) -> bool {
        self.unchanged().is_ok_and(|unchanged| unchanged)
            && node_inputs::check(&staged.join(JOURNAL)).stable()
            && self.unchanged().is_ok_and(|unchanged| unchanged)
    }

    pub(super) fn quarantine(
        &self,
        lane: &str,
        active: Option<&str>,
        plan: &[u8],
        cached: &Path,
        fresh: &Path,
    ) -> io::Result<()> {
        let key = self.key(lane, active, plan);
        let marker = self.root.join(format!("{key}.quarantine"));
        if quarantined(&marker)? {
            return Ok(());
        }
        let mut pending = NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(
            pending.as_file_mut(),
            &serde_json::json!({
                "cached_directory": cached.to_string_lossy(),
                "fresh_directory": fresh.to_string_lossy(),
            }),
        )?;
        writeln!(pending.as_file_mut())?;
        pending.as_file().sync_all()?;
        match pending.persist_noclobber(marker) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error),
        }
    }

    pub(super) fn restore(
        &self,
        lane: &str,
        active: Option<&str>,
        plan: &[u8],
        parent: &Path,
    ) -> Option<(Receipt, TempDir)> {
        if !self.unchanged().ok()? {
            return None;
        }
        let key = self.key(lane, active, plan);
        let marker = self.root.join(format!("{key}.quarantine"));
        if quarantined(&marker).ok()? {
            return None;
        }
        let path = self.root.join(&key);
        let (receipt, staging) = unpack(&path, &key, parent).ok()?;
        (node_inputs::reusable(&staging.path().join(JOURNAL), receipt.pid)
            && self.unchanged().ok()?
            && !quarantined(&marker).ok()?)
        .then_some((receipt, staging))
    }

    pub(super) fn store(
        &self,
        lane: &str,
        active: Option<&str>,
        plan: &[u8],
        source: &Path,
        receipt: Receipt,
    ) -> io::Result<()> {
        if !self.unchanged()? {
            return Ok(());
        }
        let key = self.key(lane, active, plan);
        let marker = self.root.join(format!("{key}.quarantine"));
        if quarantined(&marker)? {
            return Ok(());
        }
        let mut pending = NamedTempFile::new_in(&self.root)?;
        pack(pending.as_file_mut(), &key, source, receipt)?;
        pending.as_file().sync_all()?;
        // Validate the copied journal, rather than separately trusting the source.
        let (_, staging) = unpack(pending.path(), &key, &self.root)?;
        if !node_inputs::reusable(&staging.path().join(JOURNAL), receipt.pid) {
            return Ok(());
        }
        drop(staging);
        if self.unchanged()?
            && node_inputs::reusable(&source.join(JOURNAL), receipt.pid)
            && !quarantined(&marker)?
        {
            pending.persist(self.root.join(&key))?;
        }
        Ok(())
    }
}

fn quarantined(marker: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(marker) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn field(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn optional(digest: &mut Sha256, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => field(digest, bytes),
        None => digest.update(ABSENT.to_le_bytes()),
    }
}

fn identity(
    command: &[String],
    preload: &Path,
    timeout: Duration,
    fingerprints: &mut Fingerprints,
) -> io::Result<[u8; 32]> {
    let native_flags = env::var_os("NODE_OPTIONS");
    if command
        .iter()
        .skip(1)
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| early_input_argument(arg))
        || native_flags
            .as_deref()
            .is_some_and(|options| early_environment_input(&options.to_string_lossy()))
    {
        return Err(invalid("Node loads additional inputs before the recorder"));
    }

    let mut digest = Sha256::new();
    digest.update(VERSION);
    field(
        &mut digest,
        env::current_dir()?.as_os_str().as_encoded_bytes(),
    );
    digest.update(timeout.as_nanos().to_le_bytes());
    digest.update((command.len() as u64).to_le_bytes());
    for arg in command {
        field(&mut digest, arg.as_bytes());
    }
    let program = Path::new(
        command
            .first()
            .ok_or_else(|| invalid("missing executable"))?,
    );
    let executable = resolve_executable(program)?;
    field(&mut digest, executable.as_os_str().as_encoded_bytes());
    fingerprints.record(&mut digest, &executable, true)?;
    fingerprints.record(&mut digest, &env::current_exe()?, false)?;
    fingerprints.record(&mut digest, preload, false)?;
    optional(
        &mut digest,
        native_flags
            .as_deref()
            .map(std::ffi::OsStr::as_encoded_bytes),
    );
    for name in [
        "PATH",
        "NODE_PATH",
        "NODE_EXTRA_CA_CERTS",
        "NODE_PRESERVE_SYMLINKS",
        "NODE_PRESERVE_SYMLINKS_MAIN",
        "NODE_COMPILE_CACHE",
        "NODE_DISABLE_COMPILE_CACHE",
        "NODE_V8_COVERAGE",
        "UV_THREADPOOL_SIZE",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_AUDIT",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "DYLD_FRAMEWORK_PATH",
        "DYLD_FALLBACK_FRAMEWORK_PATH",
    ] {
        let value = env::var_os(name);
        optional(
            &mut digest,
            value.as_deref().map(std::ffi::OsStr::as_encoded_bytes),
        );
    }
    if let Some(path) = env::var_os("NODE_EXTRA_CA_CERTS").filter(|value| !value.is_empty()) {
        fingerprints.record(&mut digest, Path::new(&path), false)?;
    }
    Ok(digest.finalize().into())
}

fn early_input_argument(argument: &str) -> bool {
    let name = argument.split('=').next().unwrap_or(argument);
    let name = name.replace('_', "-");
    name.starts_with("-r")
        || matches!(
            name.as_str(),
            "--require"
                | "--import"
                | "--loader"
                | "--experimental-loader"
                | "--snapshot-blob"
                | "--experimental-config-file"
                | "--experimental-default-config-file"
                | "--env-file"
                | "--env-file-if-exists"
        )
}

fn early_environment_input(options: &str) -> bool {
    // NODE_OPTIONS joins quoted fragments into the same argument. Quoted
    // backslashes escape the next character in Node's option parser.
    let mut argument = String::new();
    let mut chars = options.chars();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                if let Some(escaped) = chars.next() {
                    argument.push(escaped);
                }
            }
            ch if ch.is_ascii_whitespace() && !quoted => {
                if early_input_argument(&argument) {
                    return true;
                }
                argument.clear();
            }
            _ => argument.push(ch),
        }
    }
    early_input_argument(&argument)
}

fn resolve_executable(program: &Path) -> io::Result<PathBuf> {
    let cwd = env::current_dir()?;
    if program.is_absolute() || program.file_name() != Some(program.as_os_str()) {
        return Ok(cwd.join(program));
    }
    #[cfg(unix)]
    {
        let path = env::var_os("PATH").ok_or_else(|| invalid("PATH is not set"))?;
        for directory in env::split_paths(&path) {
            let candidate = cwd.join(directory).join(program);
            if executable_file(&candidate) {
                return Ok(candidate);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "executable not found on PATH",
        ))
    }
    #[cfg(not(unix))]
    Err(invalid(
        "cache requires an explicit executable path on this platform",
    ))
}

#[cfg(unix)]
fn executable_file(path: &Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    fs::metadata(path).is_ok_and(|meta| meta.is_file())
        && CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
            // SAFETY: path is a valid nul-terminated C string for this call.
            unsafe {
                libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0
            }
        })
}

#[derive(Default)]
struct Fingerprints {
    #[cfg(unix)]
    files: BTreeMap<(PathBuf, bool), (FileStamp, [u8; 32])>,
}

#[cfg(unix)]
#[derive(PartialEq, Eq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    mode: u32,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
impl From<&fs::Metadata> for FileStamp {
    fn from(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            mode: metadata.mode(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

impl Fingerprints {
    fn record(&mut self, digest: &mut Sha256, path: &Path, executable: bool) -> io::Result<()> {
        let canonical = fs::canonicalize(path)?;
        #[cfg(windows)]
        if executable
            && !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(invalid(
                "cache requires an explicit .exe executable path on Windows",
            ));
        }
        #[cfg(unix)]
        if executable && !executable_file(&canonical) {
            return Err(invalid("command is not executable"));
        }

        field(digest, path.as_os_str().as_encoded_bytes());
        field(digest, canonical.as_os_str().as_encoded_bytes());
        let mut file = regular(&canonical)?;
        let before = file.metadata()?;
        #[cfg(unix)]
        let (key, stamp) = ((canonical, executable), FileStamp::from(&before));
        #[cfg(unix)]
        if let Some((cached, fingerprint)) = self.files.get(&key)
            && cached == &stamp
        {
            digest.update(fingerprint);
            return Ok(());
        }

        let fingerprint = fingerprint_file(&mut file, &before, executable)?;
        digest.update(fingerprint);
        #[cfg(unix)]
        self.files.insert(key, (stamp, fingerprint));
        Ok(())
    }
}

fn fingerprint_file(
    file: &mut File,
    before: &fs::Metadata,
    executable: bool,
) -> io::Result<[u8; 32]> {
    let mut digest = Sha256::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        digest.update(before.mode().to_le_bytes());
    }
    digest.update(before.len().to_le_bytes());
    let mut remaining = before.len();
    if executable {
        remaining = remaining
            .checked_sub(2)
            .ok_or_else(|| invalid("executable is truncated"))?;
        let mut marker = [0; 2];
        file.read_exact(&mut marker)?;
        if marker == *b"#!" {
            return Err(invalid(
                "cache requires the direct executable for script interpreters",
            ));
        }
        digest.update(marker);
    }
    chunks(file, &mut io::sink(), &mut digest, remaining)?;
    verify_size(file, before)?;
    Ok(digest.finalize().into())
}

fn regular(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid("cache artifact is not a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("cache artifact is not a regular file"));
    }
    Ok(file)
}

fn verify_size(file: &mut File, before: &fs::Metadata) -> io::Result<()> {
    if file.read(&mut [0; 1])? != 0 {
        return Err(invalid("cache input changed while being read"));
    }
    let after = file.metadata()?;
    #[cfg(unix)]
    if FileStamp::from(before) != FileStamp::from(&after) {
        return Err(invalid("cache input changed while being read"));
    }
    #[cfg(not(unix))]
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(invalid("cache input changed while being read"));
    }
    Ok(())
}

fn chunks(
    reader: &mut impl Read,
    writer: &mut impl Write,
    digest: &mut Sha256,
    mut length: u64,
) -> io::Result<()> {
    let mut buffer = [0; 64 * 1024];
    while length > 0 {
        let size = length.min(buffer.len() as u64) as usize;
        let block = &mut buffer[..size];
        reader.read_exact(block)?;
        writer.write_all(block)?;
        digest.update(block);
        length -= size as u64;
    }
    Ok(())
}

fn pack(output: &mut File, key: &str, source: &Path, receipt: Receipt) -> io::Result<()> {
    let mut digest = Sha256::new();
    for bytes in [
        VERSION,
        key.as_bytes(),
        &receipt.pid.to_le_bytes(),
        &receipt.exit_code.to_le_bytes(),
    ] {
        output.write_all(bytes)?;
        digest.update(bytes);
    }
    for &(name, required) in ARTIFACTS {
        match regular(&source.join(name)) {
            Ok(mut file) => {
                let before = file.metadata()?;
                let size = before.len().to_le_bytes();
                output.write_all(&size)?;
                digest.update(size);
                chunks(&mut file, output, &mut digest, before.len())?;
                verify_size(&mut file, &before)?;
            }
            Err(error) if !required && error.kind() == io::ErrorKind::NotFound => {
                let absent = ABSENT.to_le_bytes();
                output.write_all(&absent)?;
                digest.update(absent);
            }
            Err(error) => return Err(error),
        }
    }
    output.write_all(&digest.finalize())
}

fn take<const N: usize>(input: &mut impl Read, digest: &mut Sha256) -> io::Result<[u8; N]> {
    let mut value = [0; N];
    input.read_exact(&mut value)?;
    digest.update(value);
    Ok(value)
}

fn unpack(path: &Path, key: &str, parent: &Path) -> io::Result<(Receipt, TempDir)> {
    let mut file = regular(path)?;
    let length = file.metadata()?.len();
    let mut digest = Sha256::new();
    if take::<{ VERSION.len() }>(&mut file, &mut digest)? != VERSION
        || take::<64>(&mut file, &mut digest)? != key.as_bytes()
    {
        return Err(invalid("cache entry has different identity"));
    }
    let receipt = Receipt {
        pid: u32::from_le_bytes(take(&mut file, &mut digest)?),
        exit_code: i32::from_le_bytes(take(&mut file, &mut digest)?),
    };
    if receipt.pid == 0 {
        return Err(invalid("cache entry has an invalid producer"));
    }
    let mut remaining = length.saturating_sub((VERSION.len() + 64 + 8 + 32) as u64);
    let staging = tempfile::tempdir_in(parent)?;
    for &(name, required) in ARTIFACTS {
        let size = u64::from_le_bytes(take(&mut file, &mut digest)?);
        let available = remaining
            .checked_sub(8)
            .ok_or_else(|| invalid("cache entry is truncated"))?;
        if size == ABSENT {
            if required {
                return Err(invalid("cache entry omits a required artifact"));
            }
            remaining = available;
        } else {
            remaining = available
                .checked_sub(size)
                .ok_or_else(|| invalid("cache artifact is truncated"))?;
            let mut output = File::create_new(staging.path().join(name))?;
            chunks(&mut file, &mut output, &mut digest, size)?;
        }
    }
    let mut expected = [0; 32];
    file.read_exact(&mut expected)?;
    if remaining != 0 || digest.finalize()[..] != expected || file.read(&mut [0; 1])? != 0 {
        return Err(invalid("cache entry digest does not match"));
    }
    Ok((receipt, staging))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarantine_preserves_artifacts_and_blocks_only_the_affected_entry() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("cache");
        let input = temp.path().join("input.txt");
        let preload = temp.path().join("preload.ts");
        fs::write(&input, b"input").unwrap();
        fs::write(&preload, b"").unwrap();
        let executable = env::current_exe()
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        let cache = Cache::open(&root, &[executable], &preload, Duration::from_secs(5)).unwrap();
        let source = temp.path().join("fresh");
        fs::create_dir(&source).unwrap();
        for artifact in [CAPTURE, STDOUT, STDERR] {
            fs::write(source.join(artifact), b"original").unwrap();
        }
        let journal = [
            serde_json::json!({"kind":"begin", "pid":1, "thread":0}),
            serde_json::json!({
                "kind":"read", "pid":1, "thread":0, "path":input,
                "digest":format!("{:x}", Sha256::digest(b"input")),
            }),
            serde_json::json!({"kind":"end", "pid":1, "thread":0}),
        ];
        let mut output = File::create(source.join(JOURNAL)).unwrap();
        for record in journal {
            writeln!(output, "{record}").unwrap();
        }
        drop(output);

        let receipt = Receipt {
            pid: 1,
            exit_code: 0,
        };
        cache
            .store("mutant", Some("one"), b"plan", &source, receipt)
            .unwrap();
        let (_, before) = cache
            .restore("mutant", Some("one"), b"plan", temp.path())
            .unwrap();
        assert!(cache.audit_inputs_current(before.path()));
        fs::write(&input, b"changed input").unwrap();
        assert!(!cache.audit_inputs_current(before.path()));
        fs::write(&input, b"input").unwrap();
        let key = cache.key("mutant", Some("one"), b"plan");
        let entry = root.join(&key);
        let saved = fs::read(&entry).unwrap();
        cache
            .quarantine("mutant", Some("one"), b"plan", before.path(), &source)
            .unwrap();
        let marker = root.join(format!("{key}.quarantine"));
        let evidence: serde_json::Value =
            serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        assert_eq!(
            evidence["cached_directory"],
            before.path().to_string_lossy().as_ref()
        );
        assert_eq!(
            evidence["fresh_directory"],
            source.to_string_lossy().as_ref()
        );

        fs::write(&marker, b"invalid marker contents").unwrap();
        cache
            .quarantine("mutant", Some("one"), b"plan", &source, before.path())
            .unwrap();
        assert_eq!(fs::read(&marker).unwrap(), b"invalid marker contents");
        assert!(
            cache
                .restore("mutant", Some("one"), b"plan", temp.path())
                .is_none()
        );
        fs::write(source.join(STDOUT), b"different").unwrap();
        cache
            .store("mutant", Some("one"), b"plan", &source, receipt)
            .unwrap();
        assert_eq!(fs::read(entry).unwrap(), saved);
        cache
            .store("mutant", Some("two"), b"plan", &source, receipt)
            .unwrap();
        assert!(
            cache
                .restore("mutant", Some("two"), b"plan", temp.path())
                .is_some()
        );
    }

    #[test]
    fn cache_bypasses_node_inputs_loaded_before_the_recorder() {
        for argument in [
            "-r",
            "-r=first.cjs",
            "--require=first.cjs",
            "--import",
            "--experimental_loader=loader.mjs",
            "--env-file-if-exists=file.env",
        ] {
            assert!(early_input_argument(argument), "{argument}");
        }
        for options in [
            r#"--enable-source-maps "--require=folder with spaces/first.cjs""#,
            r#"--re"qui"re=first.cjs --trace-warnings"#,
            r#"--experimental-loader "preload/\"custom\".mjs""#,
            "-r first.cjs",
        ] {
            assert!(early_environment_input(options), "{options}");
        }
        assert!(!early_environment_input(
            "--trace-warnings --enable-source-maps"
        ));
        assert!(!early_input_argument("--report-compact"));
    }
}
