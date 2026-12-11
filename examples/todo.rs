#[path = "todo/app.rs"]
mod app;

use std::{env, error::Error, fs, process::ExitCode};

use app::{Command, TodoApp};
use tenkei::{compare, read_trace};

const LAW: &str = "todo.unique_ids";

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (path, allow_duplicate) = match args.as_slice() {
        [path] => (path, false),
        [path, flag] if flag == "--allow-duplicate" => (path, true),
        _ => return Err("usage: cargo run --example todo -- <trace> [--allow-duplicate]".into()),
    };

    let steps = read_trace(&fs::read_to_string(path)?)?;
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

    match compare(LAW, &expected, &actual) {
        Ok(()) => {
            println!("Todo trace passed ({} states).", actual.len());
            Ok(ExitCode::SUCCESS)
        }
        Err(mismatch) => {
            eprintln!("{}", serde_json::to_string(&mismatch)?);
            Ok(ExitCode::from(1))
        }
    }
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("{error}");
        ExitCode::from(2)
    })
}
