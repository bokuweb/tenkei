use std::{
    error::Error,
    fs::{self, File},
    io,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

use tenkei::{
    campaign::ReplayArtifact,
    process::{self, Completion as ProcessCompletion},
    replay_guard::{Completion, HistorySelection, REQUEST_ENV, Request, Verdict, completions_path},
};

pub fn run(args: &[String]) -> Result<u8, Box<dyn Error>> {
    let split = args
        .iter()
        .position(|argument| argument == "--")
        .filter(|split| split + 1 < args.len())
        .ok_or("replay requires -- <test command>")?;
    let options = &args[..split];
    let command = &args[split + 1..];
    let mut artifact = None;
    let mut test = None;
    let mut selection = None;
    let mut timeout = None;
    let (flags, remainder) = options.as_chunks::<2>();
    for [flag, value] in flags {
        match (flag.as_str(), value.as_str()) {
            ("--artifact", value) if artifact.is_none() && !value.is_empty() => {
                artifact = Some(PathBuf::from(value));
            }
            ("--test", value) if test.is_none() && !value.trim().is_empty() => {
                test = Some(value.to_owned());
            }
            ("--history", "original") if selection.is_none() => {
                selection = Some(HistorySelection::Original);
            }
            ("--history", "reduced") if selection.is_none() => {
                selection = Some(HistorySelection::Reduced);
            }
            ("--timeout-ms", value) if timeout.is_none() => {
                let milliseconds = value.parse::<u64>()?;
                if milliseconds == 0 {
                    return Err("replay timeout must be positive".into());
                }
                timeout = Some(Duration::from_millis(milliseconds));
            }
            _ => return Err(format!("invalid replay option: {flag} {value}").into()),
        }
    }
    if let [flag] = remainder {
        return Err(format!("missing replay option value: {flag}").into());
    }
    let artifact: ReplayArtifact = serde_json::from_reader(File::open(
        artifact.ok_or("replay requires --artifact <file>")?,
    )?)?;
    if artifact.law.trim().is_empty()
        || artifact.witness.checkpoint.trim().is_empty()
        || (!artifact.witness.path.is_empty() && !artifact.witness.path.starts_with('/'))
    {
        return Err("replay artifact needs a law, named checkpoint, and JSON Pointer".into());
    }
    let request = Request {
        test: test.ok_or("replay requires --test <adapter id>")?,
        selection: selection.unwrap_or(HistorySelection::Reduced),
        artifact,
    };

    let scratch = tempfile::tempdir()?;
    let request_path = scratch.path().canonicalize()?.join("request.json");
    serde_json::to_writer(File::create(&request_path)?, &request)?;
    let mut child = Command::new(&command[0]);
    child
        .args(&command[1..])
        .env(REQUEST_ENV, &request_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(io::stderr()));
    let ProcessCompletion::Exited(status) = process::run(&mut child, timeout)? else {
        return Err(format!(
            "replay test {:?} for {:?} exceeded its {:?} deadline",
            request.test,
            request.artifact.law,
            timeout.expect("only a bounded replay can time out"),
        )
        .into());
    };
    let lines = match fs::read_to_string(completions_path(&request_path)) {
        Ok(lines) => lines,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut records = lines.lines();
    let first = records.next().ok_or_else(|| {
        format!(
            "replay never ran test {:?} for {:?} (command {status})",
            request.test, request.artifact.law
        )
    })?;
    if records.next().is_some() {
        return Err("replay produced more than one completion".into());
    }
    let completion: Completion = serde_json::from_str(first)?;
    if !request.matches(&completion)? {
        return Err("replay completion does not match the requested law, test, and history".into());
    }
    println!("{}", serde_json::to_string_pretty(&completion)?);
    if !status.success() {
        return Err(format!("replay test command failed: {status}").into());
    }
    Ok(match completion.verdict {
        Verdict::Passed => 0,
        Verdict::Violation(_) => 1,
        Verdict::ExecutionError(_) => 2,
    })
}
