use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

use serde::Serialize;
use tenkei::evidence::{ObservationEvidence, ObservationRoute};

use super::{TestRun, extract};

pub(super) const CAPTURE_FILE: &str = "observations.ndjson";

// A second row for the same key makes it impossible to pair executions.
type Capture = BTreeMap<ObservationRoute, Option<String>>;

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Classification {
    NotObserved,
    Missing,
    Indeterminate,
    NotJudged,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Issue {
    InvalidBaselineCapture,
    BaselineReplayFailed,
    InvalidBaselineReplayCapture,
    InvalidMutantCapture,
}

#[derive(Serialize)]
struct RouteDiagnostic {
    key: ObservationRoute,
    classification: Classification,
}

#[derive(Serialize)]
pub(super) struct Diagnostic {
    classification: Classification,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<Issue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    routes: Vec<RouteDiagnostic>,
}

impl Diagnostic {
    fn indeterminate(issue: Issue) -> Self {
        Self {
            classification: Classification::Indeterminate,
            issue: Some(issue),
            routes: Vec::new(),
        }
    }
}

fn read_capture(logs: &Path, law: &str) -> io::Result<Capture> {
    let path = logs.join(CAPTURE_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular observation capture file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Capture::new()),
        Err(error) => return Err(error),
    }
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = open.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular observation capture file",
        ));
    }
    let mut reader = BufReader::new(file.take(metadata.len()));
    let mut line = Vec::new();
    let mut records = Capture::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if !line.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete observation capture record",
            ));
        }
        let record: ObservationEvidence = serde_json::from_slice(&line)?;
        line.clear();
        if !record.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid observation capture",
            ));
        }
        let (key, digest) = record.into_parts();
        if key.law == law {
            records
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(digest));
        }
    }
    Ok(records)
}

pub(super) struct CleanObservations(Result<(Capture, Capture), Issue>);

impl CleanObservations {
    pub(super) fn repeat_baseline(
        runner: &TestRun<'_>,
        scratch: &Path,
        archive: &Path,
        revision: &str,
        output: &Path,
    ) -> Option<Self> {
        runner
            .observe
            .then(|| Self(Self::capture(runner, scratch, archive, revision, output)))
    }

    fn capture(
        runner: &TestRun<'_>,
        scratch: &Path,
        archive: &Path,
        revision: &str,
        output: &Path,
    ) -> Result<(Capture, Capture), Issue> {
        let first = read_capture(&output.join("baseline"), runner.law)
            .map_err(|_| Issue::InvalidBaselineCapture);
        let clean = scratch.join("baseline-replay");
        let logs = output.join("baseline-replay");
        extract(revision, archive, &clean).map_err(|_| Issue::BaselineReplayFailed)?;
        if !runner.baseline_passes(&clean, &logs).unwrap_or(false) {
            return Err(Issue::BaselineReplayFailed);
        }
        let again =
            read_capture(&logs, runner.law).map_err(|_| Issue::InvalidBaselineReplayCapture)?;
        Ok((first?, again))
    }

    pub(super) fn compare(&self, logs: &Path, law: &str) -> Diagnostic {
        let (first, again) = match &self.0 {
            Ok(captures) => captures,
            Err(issue) => return Diagnostic::indeterminate(*issue),
        };
        let Ok(mutant) = read_capture(logs, law) else {
            return Diagnostic::indeterminate(Issue::InvalidMutantCapture);
        };
        let keys: BTreeSet<_> = first
            .keys()
            .chain(again.keys())
            .chain(mutant.keys())
            .collect();
        let routes: Vec<_> = keys
            .into_iter()
            .map(|key| RouteDiagnostic {
                key: key.clone(),
                classification: classify(first.get(key), again.get(key), mutant.get(key)),
            })
            .collect();
        let classification = routes
            .iter()
            .map(|route| route.classification)
            .max()
            .unwrap_or(Classification::Missing);
        Diagnostic {
            classification,
            issue: None,
            routes,
        }
    }
}

fn classify(
    first: Option<&Option<String>>,
    again: Option<&Option<String>>,
    mutant: Option<&Option<String>>,
) -> Classification {
    match (first, again, mutant) {
        (Some(None), _, _) | (_, Some(None), _) | (_, _, Some(None)) => {
            Classification::Indeterminate
        }
        (Some(Some(first)), Some(Some(again)), _) if first != again => {
            Classification::Indeterminate
        }
        (Some(Some(first)), Some(Some(_)), Some(Some(mutant))) if first != mutant => {
            Classification::NotJudged
        }
        (Some(Some(_)), Some(Some(_)), Some(Some(_))) => Classification::NotObserved,
        _ => Classification::Missing,
    }
}
