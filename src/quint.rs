//! Run a named test in trusted Quint source and read its command and observation trace.

use std::{error::Error, fmt, fs, io, process::Command};

use crate::{Step, read_trace};

#[derive(Debug)]
pub enum QuintError {
    InvalidIdentifier,
    Io(io::Error),
    Evaluation {
        code: Option<i32>,
        diagnostic: String,
    },
    MissingTrace,
    InvalidTrace(serde_json::Error),
}

impl fmt::Display for QuintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentifier => formatter.write_str("expected a Quint module and test name"),
            Self::Io(error) => write!(formatter, "Quint I/O failed: {error}"),
            Self::Evaluation { code, diagnostic } => {
                write!(formatter, "Quint test failed ({code:?}): {diagnostic}")
            }
            Self::MissingTrace => {
                formatter.write_str("Quint did not emit a trace for the named test")
            }
            Self::InvalidTrace(error) => write!(formatter, "Quint returned invalid ITF: {error}"),
        }
    }
}

impl Error for QuintError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidTrace(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for QuintError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Evaluate one test with a fixed seed. Source is trusted Quint code.
pub fn run_test(source: &str, module: &str, test: &str) -> Result<Vec<Step>, QuintError> {
    if !is_identifier(module) || !is_identifier(test) {
        return Err(QuintError::InvalidIdentifier);
    }

    let directory = tempfile::tempdir()?;
    let spec = directory.path().join("tenkei.qnt");
    let trace = directory.path().join("history.itf.json");
    fs::write(&spec, source)?;
    let output = Command::new("quint")
        .arg("test")
        .arg(spec)
        .args([
            format!("--main={module}"),
            format!("--match=^{test}$"),
            "--seed=1".into(),
            "--max-samples=1".into(),
        ])
        .arg("--out-itf")
        .arg(&trace)
        .output()?;

    if !output.status.success() {
        let diagnostic = [output.stderr.as_slice(), output.stdout.as_slice()]
            .iter()
            .map(|bytes| String::from_utf8_lossy(bytes))
            .filter(|text| !text.trim().is_empty())
            .map(|text| text.trim().to_owned())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(QuintError::Evaluation {
            code: output.status.code(),
            diagnostic,
        });
    }

    let contents = match fs::read_to_string(trace) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(QuintError::MissingTrace);
        }
        Err(error) => return Err(error.into()),
    };
    read_trace(&contents).map_err(QuintError::InvalidTrace)
}

fn is_identifier(value: &str) -> bool {
    let mut chars = value.bytes();
    chars
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && chars.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}
