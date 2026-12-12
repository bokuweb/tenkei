use std::ops::AsyncFn;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AsyncDriver, Driver, Evaluation, ExecutionError, History, ModelPlan, ReplayError,
    ReplayHistory, ShrinkSearch, Violation, Witness, evaluate, evaluate_with_async_model,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum FailureFingerprint {
    Comparison { law: String, witness: Witness },
    DriverSetup { message: String },
    DriverStep { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum Failure {
    Comparison(Violation),
    DriverSetup { message: String },
    DriverStep { step: usize, message: String },
}

impl Failure {
    /// The first failure's identity. Its command position may change during reduction.
    pub fn fingerprint(&self) -> FailureFingerprint {
        match self {
            Self::Comparison(violation) => FailureFingerprint::Comparison {
                law: violation.mismatch.law.clone(),
                witness: violation.witness(),
            },
            Self::DriverSetup { message } => FailureFingerprint::DriverSetup {
                message: message.clone(),
            },
            Self::DriverStep { message, .. } => FailureFingerprint::DriverStep {
                message: message.clone(),
            },
        }
    }

    fn from_evaluation(
        result: Result<Evaluation, ExecutionError>,
    ) -> Result<Option<Self>, ExecutionError> {
        match result {
            Ok(evaluation) => Ok(evaluation.violation.map(Self::Comparison)),
            Err(ExecutionError::DriverSetup { message }) => Ok(Some(Self::DriverSetup { message })),
            Err(ExecutionError::DriverStep { step, message }) => {
                Ok(Some(Self::DriverStep { step, message }))
            }
            Err(error) => Err(error),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct FailureEvidence {
    pub history: History,
    pub failure: Failure,
}

/// A portable replay artifact for either a comparison failure or a driver failure.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureReplayArtifact {
    pub law: String,
    pub fingerprint: FailureFingerprint,
    pub original: History,
    pub reduced: History,
    pub shrink_attempts: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct FailureReduction {
    pub artifact: FailureReplayArtifact,
    pub original_failure: Failure,
    pub reduced_failure: Failure,
    pub non_reproducing: Vec<FailureEvidence>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum FailureReplayError {
    Execution(ExecutionError),
    Passed,
    WrongFailure(Box<Failure>),
}

struct Reduction {
    fingerprint: FailureFingerprint,
    original: Failure,
    reduced: Failure,
    non_reproducing: Vec<FailureEvidence>,
}

impl Reduction {
    fn start(result: Result<Evaluation, ExecutionError>) -> Result<Self, ReplayError> {
        let original = Failure::from_evaluation(result)
            .map_err(ReplayError::Execution)?
            .ok_or(ReplayError::Passed)?;
        Ok(Self {
            fingerprint: original.fingerprint(),
            reduced: original.clone(),
            original,
            non_reproducing: Vec::new(),
        })
    }

    fn consider(
        &mut self,
        history: &History,
        result: Result<Evaluation, ExecutionError>,
    ) -> Result<bool, ReplayError> {
        let outcome = match Failure::from_evaluation(result) {
            Err(ExecutionError::InvalidHistory) => return Ok(false),
            outcome => outcome.map_err(ReplayError::Execution)?,
        };
        let Some(failure) = outcome else {
            return Ok(false);
        };
        if failure.fingerprint() == self.fingerprint {
            self.reduced = failure;
            return Ok(true);
        }

        self.non_reproducing.push(FailureEvidence {
            history: history.clone(),
            failure,
        });
        Ok(false)
    }

    fn finish(self, law: &str, original: History, search: ShrinkSearch) -> FailureReduction {
        FailureReduction {
            artifact: FailureReplayArtifact {
                law: law.into(),
                fingerprint: self.fingerprint,
                original,
                reduced: search.reduced,
                shrink_attempts: search.attempts,
            },
            original_failure: self.original,
            reduced_failure: self.reduced,
            non_reproducing: self.non_reproducing,
        }
    }
}

/// Shrink the history while preserving its first failure and recording other encountered failures.
pub fn shrink_failure<D: Driver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    budget: usize,
) -> Result<FailureReduction, ReplayError> {
    shrink_failure_with(law, history, model, driver, budget, |_| Vec::new())
}

pub fn shrink_failure_with<D: Driver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    budget: usize,
    simplify: impl Fn(&Value) -> Vec<Value>,
) -> Result<FailureReduction, ReplayError> {
    let mut reduction = Reduction::start(evaluate(law, &history, model, driver))?;
    let mut search = ShrinkSearch::new(&history, budget);
    search.run(&simplify, |candidate| {
        reduction.consider(candidate, evaluate(law, candidate, model, driver))
    })?;
    Ok(reduction.finish(law, history, search))
}

pub async fn shrink_failure_with_async_model<D: AsyncDriver>(
    law: &str,
    history: History,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    budget: usize,
) -> Result<FailureReduction, ReplayError> {
    shrink_failure_with_async_model_and_simplifier(law, history, model, driver, budget, |_| {
        Vec::new()
    })
    .await
}

pub async fn shrink_failure_with_async_model_and_simplifier<D: AsyncDriver>(
    law: &str,
    history: History,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    budget: usize,
    simplify: impl Fn(&Value) -> Vec<Value>,
) -> Result<FailureReduction, ReplayError> {
    let mut reduction =
        Reduction::start(evaluate_with_async_model(law, &history, model, driver).await)?;
    let mut search = ShrinkSearch::new(&history, budget);
    search
        .run_async(&simplify, async |candidate: &History| {
            reduction.consider(
                candidate,
                evaluate_with_async_model(law, candidate, model, driver).await,
            )
        })
        .await?;
    Ok(reduction.finish(law, history, search))
}

impl FailureReplayArtifact {
    fn verify_failure(
        &self,
        result: Result<Evaluation, ExecutionError>,
    ) -> Result<Failure, FailureReplayError> {
        let failure = Failure::from_evaluation(result)
            .map_err(FailureReplayError::Execution)?
            .ok_or(FailureReplayError::Passed)?;
        if failure.fingerprint() == self.fingerprint {
            Ok(failure)
        } else {
            Err(FailureReplayError::WrongFailure(Box::new(failure)))
        }
    }
}

pub fn replay_failure<D: Driver>(
    artifact: &FailureReplayArtifact,
    history: ReplayHistory,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
) -> Result<Failure, FailureReplayError> {
    artifact.verify_failure(evaluate(
        &artifact.law,
        history.select(&artifact.original, &artifact.reduced),
        model,
        driver,
    ))
}

pub async fn replay_failure_with_async_model<D: AsyncDriver>(
    artifact: &FailureReplayArtifact,
    history: ReplayHistory,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
) -> Result<Failure, FailureReplayError> {
    artifact.verify_failure(
        evaluate_with_async_model(
            &artifact.law,
            history.select(&artifact.original, &artifact.reduced),
            model,
            driver,
        )
        .await,
    )
}
