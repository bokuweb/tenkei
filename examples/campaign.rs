#[path = "todo/app.rs"]
mod app;

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    fs,
    path::Path,
    process::ExitCode,
    time::Duration,
};

use app::{Command, TodoApp};
use serde_json::{Value, json};
use tenkei::{
    campaign::{
        Checkpoint, Driver, History, ModelPlan, Observation, ReplayArtifact, ReplayHistory,
        Witness, calibrate, replay, run_campaign, shrink,
    },
    quint, read_trace,
    replay_guard::ReplayGuard,
};

const LAW: &str = "todo.unique_ids";
const DUPLICATE: &str = "duplicate.add";

const TODO_SPEC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/specs/todo.qnt");

fn replay_actions(commands: &[Value]) -> Option<Vec<String>> {
    let (initial, commands) = commands.split_first()?;
    if !matches!(
        serde_json::from_value(initial.clone()).ok()?,
        Command::Start([])
    ) {
        return None;
    }
    let mut actions = vec!["init".into()];
    for command in commands {
        let action = match serde_json::from_value(command.clone()).ok()? {
            Command::Start([]) => return None,
            Command::Add { id, title } => {
                if title.contains('"') {
                    return None;
                }
                format!(r#"add({{ id: {id}, title: "{title}" }})"#)
            }
            Command::Toggle(id) => format!("toggle({id})"),
            Command::Remove(id) => format!("remove({id})"),
        };
        actions.push(action);
    }
    Some(actions)
}

fn model(commands: &[Value]) -> ModelPlan {
    let Some(actions) = replay_actions(commands) else {
        return Ok(None);
    };
    let runner = quint::Runner {
        timeout: Some(Duration::from_secs(15)),
        ..Default::default()
    };
    let steps = runner
        .run_actions(Path::new(TODO_SPEC), "todo", &actions)
        .map_err(|error| error.to_string())?;
    if steps.iter().map(|step| &step.command).ne(commands) {
        return Err("Quint replay returned different commands".into());
    }
    let duplicate = steps
        .iter()
        .position(|step| step.expected["status"] == "duplicate");
    let step = duplicate.unwrap_or(0);
    let status = steps[step]
        .expected
        .get("status")
        .and_then(Value::as_str)
        .ok_or("Quint replay returned no Todo status")?;
    Ok(Some(vec![Checkpoint {
        step,
        name: if duplicate.is_some() {
            DUPLICATE
        } else {
            "start"
        }
        .into(),
        expected: json!({"status": status}),
    }]))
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

    if let [mode, rest @ ..] = arguments.as_slice()
        && mode == "--guarded"
    {
        let allow_duplicate = match rest {
            [] => false,
            [flag] if flag == "--allow-duplicate" => true,
            _ => return Err("usage: campaign --guarded [--allow-duplicate]".into()),
        };
        let selected =
            ReplayGuard::select(LAW, "todo.lifecycle")?.ok_or("no guarded Todo replay selected")?;
        selected.evaluate(&model, &|| Ok(driver(allow_duplicate)))?;
        return Ok(());
    }

    let [fixture, artifact_path] = arguments.as_slice() else {
        return Err(
            "usage: campaign <trace> <replay-output.json> | --replay <replay-output.json> | --guarded [--allow-duplicate]".into(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_title_that_could_close_a_quint_string() {
        let commands = [
            json!({"tag":"Start","value":[]}),
            json!({"tag":"Add","value":{"id":1,"title":"a\x22b"}}),
        ];

        assert!(replay_actions(&commands).is_none());
    }

    #[test]
    fn rejects_a_candidate_without_initialization() {
        assert!(replay_actions(&[json!({"tag":"Toggle","value":1})]).is_none());
    }

    #[test]
    fn rejects_a_second_initialization() {
        let initial = json!({"tag":"Start","value":[]});
        assert!(replay_actions(&[initial.clone(), initial]).is_none());
    }
}
