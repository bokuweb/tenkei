use std::{env, error::Error, fs, process::ExitCode};

use serde::{Deserialize, Serialize};
use tenkei::{compare, read_trace};

const LAW: &str = "todo.unique_ids";

#[derive(Deserialize)]
#[serde(tag = "tag", content = "value", deny_unknown_fields)]
enum Command {
    Start([(); 0]),
    Add { id: i64, title: String },
    Toggle(i64),
    Remove(i64),
}

#[derive(Serialize)]
struct Todo {
    id: i64,
    title: String,
    done: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Ready,
    Added,
    Duplicate,
    Toggled,
    Removed,
    Missing,
}

#[derive(Serialize)]
struct Observation<'a> {
    status: Status,
    todos: &'a [Todo],
}

#[derive(Default)]
struct TodoApp {
    todos: Vec<Todo>,
}

impl TodoApp {
    fn apply(&mut self, command: Command, allow_duplicate: bool) -> Observation<'_> {
        let status = match command {
            Command::Start([]) => Status::Ready,
            Command::Add { id, title } => {
                if self.todos.iter().any(|todo| todo.id == id) && !allow_duplicate {
                    Status::Duplicate
                } else {
                    self.todos.push(Todo {
                        id,
                        title,
                        done: false,
                    });
                    Status::Added
                }
            }
            Command::Toggle(id) => match self.todos.iter_mut().find(|todo| todo.id == id) {
                Some(todo) => {
                    todo.done = !todo.done;
                    Status::Toggled
                }
                None => Status::Missing,
            },
            Command::Remove(id) => match self.todos.iter().position(|todo| todo.id == id) {
                Some(index) => {
                    self.todos.remove(index);
                    Status::Removed
                }
                None => Status::Missing,
            },
        };

        Observation {
            status,
            todos: &self.todos,
        }
    }
}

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
