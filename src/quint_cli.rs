use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;
use tenkei::quint::{Runner, Verification, VerificationOutcome};

pub(crate) const USAGE: &str = "tenkei verify <spec> --invariant <name> --max-steps <n> [--main <module>] [--init <action>] [--step <action>] [--timeout-ms <ms>]";

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Report {
    Verified,
    Violated { counterexample: Option<Value> },
}

pub(crate) fn run(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let [spec, args @ ..] = args else {
        return Err(format!("usage: {USAGE}").into());
    };
    if spec.is_empty() || spec.starts_with("--") {
        return Err(format!("usage: {USAGE}").into());
    }

    let mut options = BTreeMap::new();
    for pair in args.chunks(2) {
        let option = pair[0].as_str();
        if !matches!(
            option,
            "--invariant" | "--max-steps" | "--main" | "--init" | "--step" | "--timeout-ms"
        ) {
            return Err(format!("unknown verify option {option}").into());
        }
        let value = pair
            .get(1)
            .map(String::as_str)
            .filter(|value| !value.is_empty() && !value.starts_with("--"))
            .ok_or_else(|| format!("missing value for {option}"))?;
        if options.insert(option, value).is_some() {
            return Err(format!("duplicate verify option {option}").into());
        }
    }

    let get = |name| options.get(name).copied();
    let invariant = get("--invariant").ok_or("verify requires --invariant")?;
    let max_steps = get("--max-steps")
        .ok_or("verify requires --max-steps")?
        .parse()
        .map_err(|_| "--max-steps must be a nonnegative integer")?;
    let timeout = get("--timeout-ms")
        .map(|value| {
            value
                .parse::<std::num::NonZeroU64>()
                .map(|ms| Duration::from_millis(ms.get()))
                .map_err(|_| "--timeout-ms must be a positive integer")
        })
        .transpose()?;

    let runner = Runner {
        timeout,
        ..Runner::default()
    };
    let outcome = runner.verify(
        Path::new(spec),
        Verification {
            main: get("--main"),
            init: get("--init"),
            step: get("--step"),
            invariant,
            max_steps,
        },
    )?;
    let (code, report) = match outcome {
        VerificationOutcome::Verified => (ExitCode::SUCCESS, Report::Verified),
        VerificationOutcome::Violated { counterexample } => (
            ExitCode::from(1),
            Report::Violated {
                counterexample: counterexample.map(|trace| trace.itf),
            },
        ),
    };

    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, &report)?;
    writeln!(stdout)?;
    Ok(code)
}
