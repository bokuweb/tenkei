#[path = "todo/app.rs"]
mod app;

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    fs,
    process::ExitCode,
};

use app::{Command, TodoApp};
use serde_json::{Value, json};
use tenkei::{
    campaign::{
        Checkpoint, Driver, History, Observation, ReplayArtifact, ReplayHistory, Witness,
        calibrate, replay, run_campaign, shrink,
    },
    read_trace,
};

const LAW: &str = "todo.unique_ids";
const DUPLICATE: &str = "duplicate.add";

fn model(commands: &[Value]) -> Option<Vec<Checkpoint>> {
    let mut active = BTreeSet::new();
    let mut checkpoints = Vec::new();
    for (step, raw) in commands.iter().enumerate() {
        let command = serde_json::from_value::<Command>(raw.clone()).ok()?;
        if matches!(&command, Command::Start([])) != (step == 0) {
            return None;
        }
        match command {
            Command::Start([]) => {}
            Command::Add { id, .. } if active.insert(id) => {}
            Command::Add { .. } => {
                checkpoints.push(Checkpoint {
                    step,
                    name: DUPLICATE.to_owned(),
                    expected: json!({"status": "duplicate"}),
                });
                break;
            }
            Command::Toggle(_) => {}
            Command::Remove(id) => {
                active.remove(&id);
            }
        }
    }
    if checkpoints.is_empty() {
        None
    } else {
        Some(checkpoints)
    }
}

fn driver(allow_duplicate: bool) -> impl Driver {
    let mut app = TodoApp::default();
    move |command: &Value| {
        let command = serde_json::from_value::<Command>(command.clone())
            .map_err(|error| error.to_string())?;
        let observed = serde_json::to_value(app.apply(command, allow_duplicate))
            .map_err(|error| error.to_string())?;
        let status = observed
            .get("status")
            .and_then(Value::as_str)
            .ok_or("missing status")?;
        Ok(Observation {
            value: json!({"status": status}),
            reached: if status == "duplicate" {
                BTreeSet::from([DUPLICATE.into()])
            } else {
                BTreeSet::new()
            },
        })
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    if let [mode, file] = arguments.as_slice()
        && mode == "--replay"
    {
        let artifact: ReplayArtifact = serde_json::from_str(&fs::read_to_string(file)?)?;
        let failure = replay(&artifact, ReplayHistory::Reduced, &model, &|| {
            Ok(driver(true))
        })
        .map_err(|error| format!("{error:?}"))?;
        println!("{}", serde_json::to_string(&failure.mismatch)?);
        return Ok(());
    }

    let [fixture, artifact_path] = arguments.as_slice() else {
        return Err(
            "usage: campaign <trace> <replay-output.json> | --replay <replay-output.json>".into(),
        );
    };
    let history = History {
        id: "todo lifecycle".into(),
        seed: None,
        commands: read_trace(&fs::read_to_string(fixture)?)?
            .into_iter()
            .map(|step| step.command)
            .collect(),
    };
    let baseline = || Ok(driver(false));
    let fault = || Ok(driver(true));
    run_campaign(
        LAW,
        std::slice::from_ref(&history),
        &model,
        &baseline,
        &BTreeMap::from([(DUPLICATE.into(), 1)]),
    )
    .map_err(|error| format!("{error:?}"))?;
    calibrate(
        LAW,
        &history,
        &Witness {
            checkpoint: DUPLICATE.into(),
            path: "/status".into(),
        },
        &model,
        &baseline,
        &fault,
    )
    .map_err(|error| format!("{error:?}"))?;
    let artifact =
        shrink(LAW, history, &model, &fault, 100).map_err(|error| format!("{error:?}"))?;
    fs::write(artifact_path, serde_json::to_vec_pretty(&artifact)?)?;
    println!(
        "Preserved {} while reducing {} commands to {}.",
        artifact.witness.checkpoint,
        artifact.original.commands.len(),
        artifact.reduced.commands.len()
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
