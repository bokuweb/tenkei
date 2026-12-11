//! Select and execute a specific recorded replay in an external Rust test runner.

use std::{
    env,
    error::Error,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::campaign::{
    AsyncDriver, Driver, Evaluation, ExecutionError, History, ModelPlan, ReplayArtifact, evaluate,
    evaluate_with_async_model,
};

#[doc(hidden)]
pub const REQUEST_ENV: &str = "TENKEI_REPLAY_REQUEST";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySelection {
    Original,
    Reduced,
}

#[doc(hidden)]
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub test: String,
    pub selection: HistorySelection,
    pub artifact: ReplayArtifact,
}

impl Request {
    fn history(&self) -> &History {
        match self.selection {
            HistorySelection::Original => &self.artifact.original,
            HistorySelection::Reduced => &self.artifact.reduced,
        }
    }

    #[doc(hidden)]
    pub fn matches(&self, completion: &Completion) -> serde_json::Result<bool> {
        Ok(completion.test == self.test
            && completion.law == self.artifact.law
            && completion.selection == self.selection
            && completion.history_id == self.history().id
            && completion.seed == self.history().seed
            && completion.checkpoint == self.artifact.witness.checkpoint
            && completion.requested_path == self.artifact.witness.path
            && completion.commands == self.history().commands.len()
            && completion.history_sha256 == history_sha256(self.history())?)
    }
}

fn history_sha256(history: &History) -> serde_json::Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(history)?)
    ))
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Verdict {
    Passed,
    Violation(Value),
    ExecutionError(Value),
}

#[doc(hidden)]
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub test: String,
    pub law: String,
    pub selection: HistorySelection,
    pub history_id: String,
    pub seed: Option<u64>,
    pub checkpoint: String,
    pub requested_path: String,
    pub commands: usize,
    pub history_sha256: String,
    pub verdict: Verdict,
}

#[doc(hidden)]
pub fn completions_path(request: &Path) -> PathBuf {
    request.with_file_name("completions.ndjson")
}

pub struct ReplayGuard {
    request: Request,
    completions: PathBuf,
}

impl ReplayGuard {
    /// Select the request only for the named law and test adapter.
    pub fn select(law: &str, test: &str) -> Result<Option<Self>, Box<dyn Error>> {
        let Some(path) = env::var_os(REQUEST_ENV) else {
            return Ok(None);
        };
        let path = PathBuf::from(path);
        let request: Request = serde_json::from_reader(File::open(&path)?)?;
        Ok(
            (request.artifact.law == law && request.test == test).then(|| Self {
                request,
                completions: completions_path(&path),
            }),
        )
    }

    /// Evaluate the requested history with fresh driver state and record its result.
    pub fn evaluate<D: Driver>(
        self,
        model: &impl Fn(&[Value]) -> ModelPlan,
        driver: &impl Fn() -> Result<D, String>,
    ) -> Result<Verdict, Box<dyn Error>> {
        let result = evaluate(
            &self.request.artifact.law,
            self.request.history(),
            &|commands| self.require_checkpoint(model(commands)),
            driver,
        );
        self.record(result)
    }

    /// Evaluate the request with an asynchronous model and driver.
    pub async fn evaluate_async<D: AsyncDriver>(
        self,
        model: &impl AsyncFn(&[Value]) -> ModelPlan,
        driver: &impl AsyncFn() -> Result<D, String>,
    ) -> Result<Verdict, Box<dyn Error>> {
        let result = evaluate_with_async_model(
            &self.request.artifact.law,
            self.request.history(),
            &async |commands: &[Value]| self.require_checkpoint(model(commands).await),
            driver,
        )
        .await;
        self.record(result)
    }

    fn require_checkpoint(&self, plan: ModelPlan) -> ModelPlan {
        let Some(plan) = plan? else {
            return Ok(None);
        };
        let checkpoint = &self.request.artifact.witness.checkpoint;
        if !plan.iter().any(|planned| &planned.name == checkpoint) {
            return Err(format!(
                "replay model did not plan checkpoint {checkpoint:?}"
            ));
        }
        Ok(Some(plan))
    }

    fn record(self, result: Result<Evaluation, ExecutionError>) -> Result<Verdict, Box<dyn Error>> {
        let verdict = match result {
            Ok(Evaluation {
                violation: None, ..
            }) => Verdict::Passed,
            Ok(Evaluation {
                violation: Some(violation),
                ..
            }) => Verdict::Violation(serde_json::to_value(violation)?),
            Err(error) => Verdict::ExecutionError(serde_json::to_value(error)?),
        };
        let history = self.request.history();
        let completion = Completion {
            test: self.request.test.clone(),
            law: self.request.artifact.law.clone(),
            selection: self.request.selection,
            history_id: history.id.clone(),
            seed: history.seed,
            checkpoint: self.request.artifact.witness.checkpoint.clone(),
            requested_path: self.request.artifact.witness.path.clone(),
            commands: history.commands.len(),
            history_sha256: history_sha256(history)?,
            verdict,
        };
        let mut line = serde_json::to_vec(&completion)?;
        line.push(b'\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.completions)?
            .write_all(&line)?;
        Ok(completion.verdict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::campaign::{Checkpoint, Observation, Witness};
    use serde_json::json;

    #[test]
    fn completion_binds_command_contents_even_when_route_and_count_match() {
        let history = History {
            id: "sample".into(),
            seed: Some(3),
            commands: vec![json!({"operation": "before"})],
        };
        let mut request = Request {
            test: "qualified::adapter".into(),
            selection: HistorySelection::Reduced,
            artifact: ReplayArtifact {
                law: "sample.law".into(),
                witness: Witness {
                    checkpoint: "done".into(),
                    path: "".into(),
                },
                original: history.clone(),
                reduced: history,
                shrink_attempts: 0,
            },
        };
        let scratch = tempfile::tempdir().unwrap();
        let completions = completions_path(&scratch.path().join("request.json"));
        let guard = ReplayGuard {
            request: serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap(),
            completions: completions.clone(),
        };
        let result = guard
            .evaluate(
                &|_| {
                    Ok(Some(vec![Checkpoint {
                        step: 0,
                        name: "done".into(),
                        expected: json!(true),
                    }]))
                },
                &|| {
                    Ok(|_: &Value| {
                        Ok(Observation {
                            value: json!(true),
                            reached: Default::default(),
                        })
                    })
                },
            )
            .unwrap();
        assert_eq!(result, Verdict::Passed);
        let completion = serde_json::from_reader(File::open(completions).unwrap()).unwrap();
        assert!(request.matches(&completion).unwrap());
        request.artifact.reduced.commands[0] = json!({"operation": "after"});
        assert!(!request.matches(&completion).unwrap());
    }
}
