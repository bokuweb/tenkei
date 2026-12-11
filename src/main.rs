mod itf;
mod playbook;

use std::{env, error::Error, fs::File, io, process::ExitCode};

use serde::Deserialize;
use tenkei::{Mismatch, Observation, compare};

use itf::{Command, Trace};
use playbook::Playbook;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    expected: Vec<Observation>,
    actual: Vec<Observation>,
}

fn replay(path: &str, allow_revoked_replay: bool) -> Result<Comparison, Box<dyn Error>> {
    let trace: Trace = serde_json::from_reader(File::open(path)?)?;
    if trace.meta.format != "ITF" || trace.meta.status != "ok" {
        return Err("expected a successful Quint ITF trace".into());
    }
    let Some((initial, steps)) = trace.states.split_first() else {
        return Err("trace has no initial state".into());
    };
    if !matches!(initial.command, Command::Start { .. }) || steps.is_empty() {
        return Err("trace must start with Start and include a replay step".into());
    }

    let mut playbook = Playbook::new(allow_revoked_replay);
    let mut expected = Vec::with_capacity(trace.states.len());
    let mut actual = Vec::with_capacity(trace.states.len());

    let mut states = trace.states.into_iter();
    let initial_state = states.next().expect("checked initial state");
    expected.push(initial_state.observation.into());
    actual.push(playbook.initial_observation());

    for state in states {
        let observed = match state.command {
            Command::Start { .. } => return Err("Start is only valid in the initial state".into()),
            Command::Save { value } => playbook.save(value),
            Command::Revoke { .. } => playbook.revoke(),
        };
        expected.push(state.observation.into());
        actual.push(observed);
    }
    Ok(Comparison { expected, actual })
}

fn run() -> Result<Result<(), Mismatch>, Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let input = match args.as_slice() {
        [command] if command == "compare" => serde_json::from_reader(io::stdin().lock())?,
        [command, path] if command == "replay" => replay(path, false)?,
        [command, path, flag] if command == "replay" && flag == "--allow-revoked-replay" => {
            replay(path, true)?
        }
        _ => {
            return Err(
                "usage: tenkei compare | tenkei replay <trace.itf.json> [--allow-revoked-replay]"
                    .into(),
            );
        }
    };
    if input.expected.is_empty() || input.actual.is_empty() {
        return Err("comparison requires an initial observation on both sides".into());
    }
    let result = compare(&input.expected, &input.actual);
    if result.is_ok() {
        println!("verified {} steps", input.actual.len() - 1);
    }
    Ok(result)
}

fn main() -> ExitCode {
    match run() {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(mismatch)) => {
            eprintln!(
                "{}",
                serde_json::to_string(&mismatch).expect("serialize mismatch")
            );
            ExitCode::from(1)
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
