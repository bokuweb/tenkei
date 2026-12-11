use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "tag", content = "value", deny_unknown_fields)]
pub enum Command {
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
pub struct Observation<'a> {
    status: Status,
    todos: &'a [Todo],
}

#[derive(Default)]
pub struct TodoApp {
    todos: Vec<Todo>,
}

impl TodoApp {
    pub fn apply(&mut self, command: Command, allow_duplicate: bool) -> Observation<'_> {
        self.apply_with_duplicate_check(command, allow_duplicate, |present| present)
    }

    pub fn apply_with_duplicate_check(
        &mut self,
        command: Command,
        allow_duplicate: bool,
        duplicate: impl FnOnce(bool) -> bool,
    ) -> Observation<'_> {
        let status = match command {
            Command::Start([]) => {
                self.todos.clear();
                Status::Ready
            }
            Command::Add { id, title } => {
                if !allow_duplicate && duplicate(self.todos.iter().any(|todo| todo.id == id)) {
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
