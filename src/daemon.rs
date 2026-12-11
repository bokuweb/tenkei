#[cfg(unix)]
mod unix {
    use std::{
        env,
        error::Error,
        fs::{self, File, Metadata},
        io::{self, Read, Seek, Write},
        net::Shutdown,
        os::unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::{CommandExt, ExitStatusExt},
        },
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    use serde::{Deserialize, Serialize};

    const MAX_REQUEST: u64 = 64 * 1024;
    const READ_TIMEOUT: Duration = Duration::from_secs(2);
    const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
    const WATCH_TIMEOUT: Duration = Duration::from_secs(60);
    const WATCH_INTERVAL: Duration = Duration::from_millis(250);
    const HEARTBEAT: u8 = 0;
    const COMPLETE: u8 = 1;

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
    enum Request {
        Status,
        Check { args: Vec<String> },
        Watch { args: Vec<String> },
        Stop,
    }

    enum Action {
        Serve,
        Send(Request),
    }

    impl Action {
        fn parse(args: &[String]) -> Result<(Self, &str), Box<dyn Error>> {
            match args {
                [command, flag, path] if flag == "--socket" => {
                    let action = match command.as_str() {
                        "serve" => Self::Serve,
                        "status" => Self::Send(Request::Status),
                        "stop" => Self::Send(Request::Stop),
                        _ => return Err(usage().into()),
                    };
                    Ok((action, path))
                }
                [command, flag, path, separator, gap_args @ ..]
                    if command == "check"
                        && flag == "--socket"
                        && separator == "--"
                        && !gap_args.is_empty() =>
                {
                    Ok((
                        Self::Send(Request::Check {
                            args: gap_args.to_vec(),
                        }),
                        path,
                    ))
                }
                [command, flag, path, watch, separator, gap_args @ ..]
                    if command == "check"
                        && flag == "--socket"
                        && watch == "--watch"
                        && separator == "--"
                        && !gap_args.is_empty() =>
                {
                    Ok((
                        Self::Send(Request::Watch {
                            args: gap_args.to_vec(),
                        }),
                        path,
                    ))
                }
                _ => Err(usage().into()),
            }
        }
    }

    fn usage() -> &'static str {
        "usage: tenkei daemon <serve|status|stop> --socket <path> | tenkei daemon check --socket <path> [--watch] -- <gap flags>"
    }

    fn socket_path(raw: &str) -> io::Result<PathBuf> {
        let path = Path::new(raw);
        let name = path
            .file_name()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "expected a socket file name")
            })?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()?;
        let metadata = fs::metadata(&parent)?;
        if !metadata.is_dir() || !private_to_current_user(&metadata) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "daemon socket must be in a private directory owned by the current user",
            ));
        }
        Ok(parent.join(name))
    }

    fn private_to_current_user(metadata: &Metadata) -> bool {
        // geteuid takes no arguments and reads the current process credentials.
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    }

    struct OwnedSocket {
        path: PathBuf,
        identity: (u64, u64),
    }

    impl Drop for OwnedSocket {
        fn drop(&mut self) {
            if fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
                metadata.file_type().is_socket()
                    && (metadata.dev(), metadata.ino()) == self.identity
            }) {
                let _ = fs::remove_file(&self.path);
            }
        }
    }

    fn bind(path: &Path) -> io::Result<(UnixListener, OwnedSocket)> {
        let listener = UnixListener::bind(path)?;
        let metadata = fs::symlink_metadata(path)?;
        let owned = OwnedSocket {
            path: path.to_owned(),
            identity: (metadata.dev(), metadata.ino()),
        };
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok((listener, owned))
    }

    fn read_request(mut stream: &UnixStream) -> Result<Request, Box<dyn Error>> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut payload = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("daemon request timed out".into());
            }
            stream.set_read_timeout(Some(remaining))?;
            let count = stream.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            if (payload.len() + count) as u64 > MAX_REQUEST {
                return Err("daemon request is too large".into());
            }
            payload.extend_from_slice(&buffer[..count]);
        }
        Ok(serde_json::from_slice(&payload)?)
    }

    struct Header {
        status: u8,
        stdout: u64,
        stderr: u64,
    }

    impl Header {
        fn write(&self, stream: &mut UnixStream) -> io::Result<()> {
            stream.write_all(&[self.status])?;
            stream.write_all(&self.stdout.to_be_bytes())?;
            stream.write_all(&self.stderr.to_be_bytes())
        }

        fn read(stream: &mut UnixStream) -> io::Result<Self> {
            let mut status = [0];
            let mut stdout = [0; 8];
            let mut stderr = [0; 8];
            stream.read_exact(&mut status)?;
            stream.read_exact(&mut stdout)?;
            stream.read_exact(&mut stderr)?;
            Ok(Self {
                status: status[0],
                stdout: u64::from_be_bytes(stdout),
                stderr: u64::from_be_bytes(stderr),
            })
        }
    }

    fn send_output(
        stream: &mut UnixStream,
        status: u8,
        stdout: &[u8],
        stderr: &[u8],
    ) -> io::Result<()> {
        Header {
            status,
            stdout: stdout.len() as u64,
            stderr: stderr.len() as u64,
        }
        .write(stream)?;
        stream.write_all(stdout)?;
        stream.write_all(stderr)
    }

    fn send_error(stream: &mut UnixStream, error: &str) -> io::Result<()> {
        send_output(stream, 2, &[], format!("{error}\n").as_bytes())
    }

    fn interrupt_check(child: &mut Child) {
        if let Ok(pid) = i32::try_from(child.id()) {
            // The worker is the leader of a process group we created. SIGINT
            // also gives cargo-mutants a chance to interrupt its own workers.
            unsafe { libc::kill(-pid, libc::SIGINT) };
            let deadline = Instant::now() + WATCH_INTERVAL;
            while Instant::now() < deadline {
                if child.try_wait().is_ok_and(|status| status.is_some()) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        } else {
            let _ = child.kill();
        }
        let _ = child.wait();
    }

    fn run_gap(args: &[String], watch: Option<&mut UnixStream>) -> io::Result<(u8, File, File)> {
        if args.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty gap arguments",
            ));
        }
        let stdout = tempfile::tempfile()?;
        let stderr = tempfile::tempfile()?;
        let mut command = Command::new(env::current_exe()?);
        command
            .arg("gap")
            .args(args)
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?);
        let result = if let Some(stream) = watch {
            stream.write_all(&[HEARTBEAT])?;
            let mut child = command.process_group(0).spawn()?;
            loop {
                if let Some(result) = child.try_wait()? {
                    break result;
                }
                thread::sleep(WATCH_INTERVAL);
                if let Err(error) = stream.write_all(&[HEARTBEAT]) {
                    interrupt_check(&mut child);
                    return Err(error);
                }
            }
        } else {
            command.status()?
        };
        let code = result
            .code()
            .or_else(|| result.signal().map(|signal| 128 + signal))
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(2);
        Ok((code, stdout, stderr))
    }

    fn send_gap_output(
        stream: &mut UnixStream,
        code: u8,
        stdout: &mut File,
        stderr: &mut File,
    ) -> io::Result<()> {
        stdout.rewind()?;
        stderr.rewind()?;
        let header = Header {
            status: code,
            stdout: stdout.metadata()?.len(),
            stderr: stderr.metadata()?.len(),
        };
        header.write(stream)?;
        copy_frame(stdout, &mut *stream, header.stdout)?;
        copy_frame(stderr, stream, header.stderr)
    }

    fn serve(path: &Path) -> Result<u8, Box<dyn Error>> {
        let (listener, _owned) = bind(path)?;
        let workspace = env::current_dir()?;
        let mut active: Option<JoinHandle<()>> = None;
        for stream in listener.incoming() {
            let mut stream = match stream {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err() {
                continue;
            }

            if active.as_ref().is_some_and(|worker| worker.is_finished())
                && let Some(worker) = active.take()
            {
                let _ = worker.join();
            }
            let busy = active.is_some();
            match read_request(&stream) {
                Ok(Request::Status) => {
                    let status = serde_json::json!({
                        "workspace": workspace,
                        "busy": busy,
                        "pid": std::process::id(),
                    });
                    let _ = send_output(&mut stream, 0, format!("{status}\n").as_bytes(), &[]);
                }
                Ok(Request::Stop) if !busy => {
                    let _ = send_output(&mut stream, 0, b"stopped\n", &[]);
                    return Ok(0);
                }
                Ok(request @ (Request::Check { .. } | Request::Watch { .. })) => {
                    let (args, watched) = match request {
                        Request::Check { args } => (args, false),
                        Request::Watch { args } => (args, true),
                        _ => unreachable!(),
                    };
                    if busy {
                        if !watched || stream.write_all(&[COMPLETE]).is_ok() {
                            let _ = send_error(&mut stream, "daemon is running a gap check");
                        }
                        continue;
                    }
                    active = Some(thread::spawn(move || {
                        let result = run_gap(&args, watched.then_some(&mut stream));
                        if watched && stream.write_all(&[COMPLETE]).is_err() {
                            return;
                        }
                        match result {
                            Ok((code, mut stdout, mut stderr)) => {
                                let _ =
                                    send_gap_output(&mut stream, code, &mut stdout, &mut stderr);
                            }
                            Err(error) => {
                                let _ = send_error(&mut stream, &error.to_string());
                            }
                        }
                    }));
                }
                Ok(_) => {
                    let _ = send_error(&mut stream, "daemon is running a gap check");
                }
                Err(error) => {
                    let _ = send_error(&mut stream, &error.to_string());
                }
            }
        }
        Ok(0)
    }

    fn copy_frame(source: impl Read, mut destination: impl Write, count: u64) -> io::Result<()> {
        if io::copy(&mut source.take(count), &mut destination)? != count {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated daemon response",
            ));
        }
        destination.flush()
    }

    fn connect(path: &Path, request: Request) -> Result<u8, Box<dyn Error>> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.file_type().is_socket() || !private_to_current_user(&metadata) {
            return Err("daemon socket is not a private socket owned by the current user".into());
        }
        let mut stream = UnixStream::connect(path)?;
        let watched = matches!(request, Request::Watch { .. });
        if watched {
            stream.set_read_timeout(Some(WATCH_TIMEOUT))?;
        } else if !matches!(request, Request::Check { .. }) {
            stream.set_read_timeout(Some(READ_TIMEOUT))?;
        }
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let payload = serde_json::to_vec(&request)?;
        if payload.len() as u64 > MAX_REQUEST {
            return Err("daemon request is too large".into());
        }
        stream.write_all(&payload)?;
        stream.shutdown(Shutdown::Write)?;
        if watched {
            let mut tag = [0];
            loop {
                stream.read_exact(&mut tag)?;
                match tag[0] {
                    HEARTBEAT => {}
                    COMPLETE => break,
                    _ => return Err("daemon does not support watched checks".into()),
                }
            }
        }
        let header = Header::read(&mut stream)?;
        copy_frame(&mut stream, io::stdout().lock(), header.stdout)?;
        copy_frame(&mut stream, io::stderr().lock(), header.stderr)?;
        Ok(header.status)
    }

    pub(super) fn run(args: &[String]) -> Result<u8, Box<dyn Error>> {
        let (action, path) = Action::parse(args)?;
        let path = socket_path(path)?;
        match action {
            Action::Serve => serve(&path),
            Action::Send(request) => connect(&path, request),
        }
    }
}

pub fn run(args: &[String]) -> Result<i32, Box<dyn std::error::Error>> {
    #[cfg(unix)]
    {
        unix::run(args).map(i32::from)
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        Err("the native gap daemon requires Unix domain sockets".into())
    }
}
