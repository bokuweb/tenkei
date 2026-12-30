use std::{
    error::Error,
    fs,
    io::{self, ErrorKind},
    process::{Command, Stdio},
};

const MISSING: &str =
    "--view needs the fukan command on PATH. See https://github.com/bokuweb/fukan";

/// Open a conform report in Fukan and wait until the viewer stops.
/// Standard output already holds the report, so the viewer prints to standard error.
pub fn open(
    traces: &[&String],
    references: &[&String],
    report: &str,
) -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("report.json");
    fs::write(&file, report)?;
    let mut command = Command::new("fukan");
    command.arg("open");
    for trace in traces {
        command.arg("--trace").arg(trace);
    }
    for reference in references {
        command.arg("--reference").arg(reference);
    }
    command
        .arg("--report")
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::from(io::stderr()));
    let _interrupt = Interrupt::defer();
    match command.status() {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(MISSING.into()),
        Err(error) => Err(error.into()),
    }
}

/// Let Ctrl+C stop the viewer without replacing Tenkei's exit code.
struct Interrupt {
    #[cfg(unix)]
    previous: libc::sighandler_t,
}

impl Interrupt {
    fn defer() -> Self {
        #[cfg(unix)]
        extern "C" fn ignore(_: libc::c_int) {}
        Self {
            // An ignored signal would stay ignored in the viewer. A handler is reset by exec.
            #[cfg(unix)]
            previous: unsafe {
                libc::signal(
                    libc::SIGINT,
                    ignore as extern "C" fn(libc::c_int) as libc::sighandler_t,
                )
            },
        }
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGINT, self.previous);
        }
    }
}
