use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use super::{
    AsyncDriver, Checkpoint, Checkpoints, Driver, Evaluation, ExecutionError, History, ModelPlan,
    Violation, Witness, drive_history, drive_history_async, validated_plan,
};

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TraceCalibration {
    pub violation: Violation,
    pub reach: BTreeMap<String, usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum TraceCalibrationError {
    BaselineExecution(ExecutionError),
    BaselineViolation(Box<Violation>),
    Corruption { message: String },
    CorruptionNotApplied,
    InvalidTraceLength { expected: usize, actual: usize },
    MutantPassed,
    WrongWitness(Box<Violation>),
}

fn judge_trace(
    law: &str,
    witness: &Witness,
    plan: Vec<Checkpoint>,
    baseline: Result<Evaluation, ExecutionError>,
    original: &[Value],
    corrupt: impl FnOnce(&[Value], &[Checkpoint]) -> Result<Option<Vec<Value>>, String>,
) -> Result<TraceCalibration, TraceCalibrationError> {
    let Evaluation { reach, violation } =
        baseline.map_err(TraceCalibrationError::BaselineExecution)?;
    if let Some(violation) = violation {
        return Err(TraceCalibrationError::BaselineViolation(Box::new(
            violation,
        )));
    }

    let corrupted = corrupt(original, &plan)
        .map_err(|message| TraceCalibrationError::Corruption { message })?
        .ok_or(TraceCalibrationError::CorruptionNotApplied)?;
    if corrupted.len() != original.len() {
        return Err(TraceCalibrationError::InvalidTraceLength {
            expected: original.len(),
            actual: corrupted.len(),
        });
    }

    let mut checkpoints = Checkpoints::new(law, plan);
    for (step, value) in corrupted.into_iter().enumerate() {
        if !checkpoints.observe(step, value.into()) {
            break;
        }
    }
    let violation = checkpoints
        .result
        .violation
        .ok_or(TraceCalibrationError::MutantPassed)?;
    if violation.witness() != *witness {
        return Err(TraceCalibrationError::WrongWitness(Box::new(violation)));
    }
    Ok(TraceCalibration { violation, reach })
}

/// Compare a corrupted copy of one passing production trace against its original checkpoints.
pub fn calibrate_trace<D: Driver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    corrupt: impl FnOnce(&[Value], &[Checkpoint]) -> Result<Option<Vec<Value>>, String>,
) -> Result<TraceCalibration, TraceCalibrationError> {
    let plan = validated_plan(history, model(&history.commands))
        .map_err(TraceCalibrationError::BaselineExecution)?;
    let mut original = Vec::with_capacity(history.commands.len());
    let baseline = drive_history(law, history, plan.clone(), driver, |observation| {
        original.push(observation.value.clone());
    });
    judge_trace(law, witness, plan, baseline, &original, corrupt)
}

/// Await the real driver before corrupting a copy of its trace.
pub async fn calibrate_trace_async<D: AsyncDriver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    corrupt: impl FnOnce(&[Value], &[Checkpoint]) -> Result<Option<Vec<Value>>, String>,
) -> Result<TraceCalibration, TraceCalibrationError> {
    calibrate_trace_with_async_model(
        law,
        history,
        witness,
        &async |commands: &[Value]| model(commands),
        driver,
        corrupt,
    )
    .await
}

/// Await the reference model and driver before corrupting a copy of their passing trace.
pub async fn calibrate_trace_with_async_model<D: AsyncDriver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    corrupt: impl FnOnce(&[Value], &[Checkpoint]) -> Result<Option<Vec<Value>>, String>,
) -> Result<TraceCalibration, TraceCalibrationError> {
    let plan = validated_plan(history, model(&history.commands).await)
        .map_err(TraceCalibrationError::BaselineExecution)?;
    let mut original = Vec::with_capacity(history.commands.len());
    let baseline = drive_history_async(law, history, plan.clone(), driver, |observation| {
        original.push(observation.value.clone());
    })
    .await;
    judge_trace(law, witness, plan, baseline, &original, corrupt)
}
