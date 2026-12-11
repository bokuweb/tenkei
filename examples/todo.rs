#[path = "todo/app.rs"]
mod app;

use std::{env, error::Error, fs, path::Path, process::ExitCode, time::Duration};

use app::{Command, TodoApp};
use tenkei::{
    Mismatch, Step, compare,
    config::{Selection, Settings, assert_registered_process, configure_process, read_process},
    quint::{Runner, Simulation},
    read_counterexample_trace, read_trace,
};

const LAW: &str = "todo.unique_ids";
const SPEC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/specs/todo.qnt");

fn replay(steps: Vec<Step>, allow_duplicate: bool) -> Result<Result<(), Mismatch>, Box<dyn Error>> {
    let mut app = TodoApp::default();
    let mut expected = Vec::with_capacity(steps.len());
    let mut actual = Vec::with_capacity(steps.len());

    for (index, step) in steps.into_iter().enumerate() {
        let command: Command = serde_json::from_value(step.command)
            .map_err(|error| format!("invalid Todo command at step {index}: {error}"))?;
        if matches!(command, Command::Start([])) != (index == 0) {
            return Err(format!("expected Start only at step 0, found mismatch at {index}").into());
        }
        expected.push(step.expected);
        actual.push(serde_json::to_value(app.apply(command, allow_duplicate))?);
    }

    Ok(compare(LAW, &expected, &actual))
}

fn sample() -> Result<ExitCode, Box<dyn Error>> {
    configure_process(Settings::new("TENKEI_TODO", Some(&[LAW]), &[])?)?;
    assert_registered_process(LAW)?;
    let config = read_process()?;
    let Selection::Broad { seed } = config.selection else {
        return Err("Todo sampling requires a seed without a replay path. To replay a specific history, pass its ITF file.".into());
    };
    let seed = u64::try_from(seed.unwrap_or(1))
        .map_err(|_| "TENKEI_TODO_SEED must be nonnegative for Quint")?;
    let runner = Runner {
        timeout: Some(Duration::from_secs(15)),
        ..Runner::default()
    };
    let histories = runner.simulate(
        Path::new(SPEC),
        Simulation {
            main: Some("todo"),
            init: None,
            step: None,
            invariant: Some("uniqueIds"),
            seed,
            max_samples: config.runs(24)?,
            max_steps: 12,
            traces: config.runs(4)?,
        },
    )?;
    let count = histories.len();
    for (index, history) in histories.into_iter().enumerate() {
        if let Err(mismatch) = replay(history, false)? {
            eprintln!("Quint history {index} at seed {seed}");
            return report_mismatch(&mismatch);
        }
    }
    println!("Compared {count} Todo histories at Quint seed {seed}.");
    Ok(ExitCode::SUCCESS)
}

fn report_mismatch(mismatch: &Mismatch) -> Result<ExitCode, Box<dyn Error>> {
    eprintln!("{}", serde_json::to_string(mismatch)?);
    Ok(ExitCode::from(1))
}

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    enum Mode {
        Normal,
        Fault,
        Counterexample,
    }
    let (path, mode) = match args.as_slice() {
        [flag] if flag == "--sample" => return sample(),
        [path] => (path, Mode::Normal),
        [path, flag] if flag == "--allow-duplicate" => (path, Mode::Fault),
        [path, flag] if flag == "--counterexample" => (path, Mode::Counterexample),
        _ => {
            return Err(
                "usage: cargo run --example todo -- <trace> [--allow-duplicate|--counterexample] | --sample".into(),
            );
        }
    };

    let source = fs::read_to_string(path)?;
    let steps = match mode {
        Mode::Counterexample => read_counterexample_trace(&source, &["/command/value"])?,
        _ => read_trace(&source)?,
    };
    let state_count = steps.len();
    match replay(steps, matches!(mode, Mode::Fault))? {
        Ok(()) => {
            println!("Todo trace passed ({state_count} states).");
            Ok(ExitCode::SUCCESS)
        }
        Err(mismatch) => report_mismatch(&mismatch),
    }
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("{error}");
        ExitCode::from(2)
    })
}
