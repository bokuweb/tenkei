mod itf;
mod object;
mod observation;
mod playbook;

use std::{
    env,
    fs::File,
    io::{self, Read},
    process::ExitCode,
};

use observation::Observation;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tenkei::{Mismatch, compare};

use itf::{Command, Trace};
use playbook::Playbook;

type Error = Box<dyn std::error::Error>;
const USAGE: &str = "usage: playbook replay <trace.itf.json> [--allow-revoked-replay]\n       playbook decode <trace.itf.json>\n       playbook compare < comparison.json";
const INPUT_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Serialize)]
struct Decoded {
    law: String,
    commands: Vec<Command>,
    expected: Vec<Observation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    law: String,
    #[serde(deserialize_with = "object::objects")]
    expected: Vec<Observation>,
    #[serde(deserialize_with = "object::objects")]
    actual: Vec<Observation>,
}

fn read_json<T: DeserializeOwned>(reader: impl Read) -> Result<T, Error> {
    let mut bytes = Vec::new();
    reader.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err("JSON input exceeds 16 MiB".into());
    }
    let mut d = serde_json::Deserializer::from_slice(&bytes);
    let input = object::object(&mut d)?;
    d.end()?;
    Ok(input)
}

fn check_law(law: &str) -> Result<(), Error> {
    if law.is_empty()
        || law.len() > 128
        || !law
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(
            "law must contain 1 to 128 ASCII letters, digits, dots, underscores or hyphens".into(),
        );
    }
    Ok(())
}

fn decode(path: &str) -> Result<Decoded, Error> {
    let trace: Trace = read_json(File::open(path)?)?;
    if trace.meta.format != "ITF" || trace.meta.status != "ok" {
        return Err("expected a successful Quint ITF trace".into());
    }
    if trace.states.len() < 2 {
        return Err("trace requires an initial state and at least one step".into());
    }
    let law = trace.states[0].law.clone();
    check_law(&law)?;
    let mut commands = Vec::with_capacity(trace.states.len());
    let mut expected = Vec::with_capacity(trace.states.len());
    for (step, state) in trace.states.into_iter().enumerate() {
        if state.law != law {
            return Err(format!("law changed at step {step}").into());
        }
        if matches!(state.command, Command::Start { .. }) != (step == 0) {
            return Err(format!("expected Start exactly at step 0, invalid step {step}").into());
        }
        commands.push(state.command);
        expected.push(state.observation.into());
    }
    Ok(Decoded {
        law,
        commands,
        expected,
    })
}

fn replay(path: &str, allow_revoked_replay: bool) -> Result<Comparison, Error> {
    let Decoded {
        law,
        commands,
        expected,
    } = decode(path)?;
    let mut playbook = Playbook::new(allow_revoked_replay);
    let actual = commands
        .into_iter()
        .map(|command| match command {
            Command::Start { .. } => playbook.initial_observation(),
            Command::Save { value } => playbook.save(value),
            Command::Revoke { .. } => playbook.revoke(),
        })
        .collect();
    Ok(Comparison {
        law,
        expected,
        actual,
    })
}

fn run() -> Result<Result<(), Mismatch>, Error> {
    let args: Vec<_> = env::args().skip(1).collect();
    let input = match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return Ok(Ok(()));
        }
        [command, path] if command == "decode" => {
            serde_json::to_writer(io::stdout().lock(), &decode(path)?)?;
            return Ok(Ok(()));
        }
        [command] if command == "compare" => {
            let input: Comparison = read_json(io::stdin().lock())?;
            check_law(&input.law)?;
            input
        }
        [command, path] if command == "replay" => replay(path, false)?,
        [command, path, flag] if command == "replay" && flag == "--allow-revoked-replay" => {
            replay(path, true)?
        }
        _ => return Err(USAGE.into()),
    };
    if input.expected.is_empty() || input.actual.is_empty() {
        return Err("comparison requires an initial observation on both sides".into());
    }
    let values = |items: &[Observation]| {
        items
            .iter()
            .map(serde_json::to_value)
            .collect::<serde_json::Result<Vec<_>>>()
    };
    let result = compare(
        &input.law,
        &values(&input.expected)?,
        &values(&input.actual)?,
    );
    if result.is_ok() {
        let count = input.actual.len() - 1;
        let unit = if count == 1 { "step" } else { "steps" };
        println!("verified {count} {unit} ({})", input.law);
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
