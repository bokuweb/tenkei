#[path = "todo/app.rs"]
mod app;

use std::{env, error::Error, fs, path::Path, process::ExitCode, time::Duration};

use app::{Command, TodoApp};
use serde_json::Value;
use tenkei::{
    Mismatch, Step, compare,
    config::{Selection, Settings, assert_registered_process, configure_process, read_process},
    evidence::{
        EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence,
    },
    mutation::{MutationSwitch, RUNTIME_VIOLATION_EXIT_CODE, with_mutation_switch},
    quint::{Runner, Simulation},
    read_counterexample_trace, read_trace,
    registry::HistoryRoute,
};

const LAW: &str = "todo.unique_ids";
const SPEC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/specs/todo.qnt");

struct Observations {
    expected: Vec<Value>,
    actual: Vec<Value>,
}

fn drive(
    steps: Vec<Step>,
    mut apply: impl FnMut(&mut TodoApp, Command) -> serde_json::Result<Value>,
) -> Result<Observations, Box<dyn Error>> {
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
        actual.push(apply(&mut app, command)?);
    }

    Ok(Observations { expected, actual })
}

fn replay(steps: Vec<Step>, allow_duplicate: bool) -> Result<Result<(), Mismatch>, Box<dyn Error>> {
    let observations = drive(steps, |app, command| {
        serde_json::to_value(app.apply(command, allow_duplicate))
    })?;
    Ok(compare(LAW, &observations.expected, &observations.actual))
}

fn runtime_replay(comparison: bool) -> Result<ExitCode, Box<dyn Error>> {
    let mut runtime = MutationSwitch::from_environment()?;
    let steps = read_trace(include_str!("../fixtures/todo-lifecycle.itf.json"))?;
    let (observations, runtime) = if comparison {
        runtime.declare("todo.duplicate.comparison");
        runtime.declare("todo.toggle.comparison");
        with_mutation_switch(runtime, || {
            drive(steps, |app, command| {
                serde_json::to_value(app.apply(command, false))
            })
        })
    } else {
        const SITE: &str = "todo.duplicate.skip";
        runtime.declare(SITE);
        let observations = drive(steps, |app, command| {
            let observation = app.apply_with_duplicate_check(command, false, |present| {
                runtime.choose(SITE, present, false)
            });
            serde_json::to_value(observation)
        });
        (observations, runtime)
    };
    let observations = observations?;
    let key = ObservationRoute {
        law: LAW.into(),
        test: "todo-runtime".into(),
        route: HistoryRoute::FixedHistory {
            id: "todo-lifecycle".into(),
        },
    };
    runtime
        .evidence(ObservationEvidence::new(key.clone(), &observations.actual)?)
        .append_to_capture()?;
    if let Err(mismatch) = compare(LAW, &observations.expected, &observations.actual) {
        let evidence = RoutedLawEvidence {
            test: key.test,
            route: key.route,
            kind: EvidenceKind::Behavior,
            witness: LawEvidence {
                law: mismatch.law,
                checkpoint: mismatch.step.to_string(),
                path: mismatch.path,
            },
        };
        eprintln!("{evidence}");
        return Ok(ExitCode::from(RUNTIME_VIOLATION_EXIT_CODE));
    }
    Ok(ExitCode::SUCCESS)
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
        [flag] if flag == "--runtime" => return runtime_replay(false),
        [flag] if flag == "--runtime-comparison" => return runtime_replay(true),
        [path] => (path, Mode::Normal),
        [path, flag] if flag == "--allow-duplicate" => (path, Mode::Fault),
        [path, flag] if flag == "--counterexample" => (path, Mode::Counterexample),
        _ => {
            return Err(
                "usage: cargo run --example todo -- <trace> [--allow-duplicate|--counterexample] | --sample | --runtime | --runtime-comparison".into(),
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
