use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    ops::{AsyncFn, AsyncFnMut},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Mismatch, compare};

mod fidelity;
pub use fidelity::{
    Failure, FailureEvidence, FailureFingerprint, FailureReduction, FailureReplayArtifact,
    FailureReplayError, replay_failure, replay_failure_with_async_model, shrink_failure,
    shrink_failure_with, shrink_failure_with_async_model,
    shrink_failure_with_async_model_and_simplifier,
};

mod trace;
pub use trace::{
    TraceCalibration, TraceCalibrationError, calibrate_trace, calibrate_trace_async,
    calibrate_trace_with_async_model,
};

/// Find the first allowed state at or after `from` that matches the observation.
///
/// Keep the returned index for the next observation. States can repeat or be
/// skipped, but a subsequent observation cannot precede that index.
pub fn forward_cut<T>(
    cuts: &[T],
    observed: &T,
    from: usize,
    mut same: impl FnMut(&T, &T) -> bool,
) -> Option<usize> {
    cuts.get(from..)?
        .iter()
        .position(|allowed| same(allowed, observed))
        .map(|offset| from + offset)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub id: String,
    pub seed: Option<u64>,
    pub commands: Vec<Value>,
}

impl History {
    pub fn generated(
        id: impl Into<String>,
        seed: u64,
        generate: impl FnOnce(u64) -> Vec<Value>,
    ) -> Self {
        Self {
            id: id.into(),
            seed: Some(seed),
            commands: generate(seed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub step: usize,
    pub name: String,
    pub expected: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub value: Value,
    pub reached: BTreeSet<String>,
}

impl From<Value> for Observation {
    fn from(value: Value) -> Self {
        Self {
            value,
            reached: BTreeSet::new(),
        }
    }
}

pub type ModelPlan = Result<Option<Vec<Checkpoint>>, String>;

pub trait Driver {
    fn drive(&mut self, command: &Value) -> Result<Observation, String>;
}

impl<F> Driver for F
where
    F: FnMut(&Value) -> Result<Observation, String>,
{
    fn drive(&mut self, command: &Value) -> Result<Observation, String> {
        self(command)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ExecutionError {
    InvalidHistory,
    Model { message: String },
    InvalidPlan { reason: String },
    DriverSetup { message: String },
    DriverStep { step: usize, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Witness {
    pub checkpoint: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Violation {
    pub checkpoint: String,
    pub mismatch: Mismatch,
}

impl Violation {
    pub fn witness(&self) -> Witness {
        Witness {
            checkpoint: self.checkpoint.clone(),
            path: self.mismatch.path.clone(),
        }
    }
}

#[must_use = "an evaluation can hold a violation. Check that violation is None"]
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Evaluation {
    pub reach: BTreeMap<String, usize>,
    pub violation: Option<Violation>,
}

pub trait AsyncDriver {
    fn drive(&mut self, command: &Value) -> impl Future<Output = Result<Observation, String>>;
}

impl<F> AsyncDriver for F
where
    F: AsyncFnMut(&Value) -> Result<Observation, String>,
{
    async fn drive(&mut self, command: &Value) -> Result<Observation, String> {
        self(command).await
    }
}

fn validated_plan(history: &History, plan: ModelPlan) -> Result<Vec<Checkpoint>, ExecutionError> {
    let mut plan = plan
        .map_err(|message| ExecutionError::Model { message })?
        .ok_or(ExecutionError::InvalidHistory)?;
    if plan.is_empty() {
        return Err(ExecutionError::InvalidPlan {
            reason: "model produced no checkpoints".into(),
        });
    }
    let mut names = BTreeSet::new();
    for checkpoint in &plan {
        if checkpoint.step >= history.commands.len()
            || checkpoint.name.trim().is_empty()
            || !names.insert(checkpoint.name.as_str())
        {
            return Err(ExecutionError::InvalidPlan {
                reason: format!(
                    "checkpoint {:?} at step {} needs a unique nonblank name and an existing step",
                    checkpoint.name, checkpoint.step
                ),
            });
        }
    }
    plan.sort_by_key(|checkpoint| checkpoint.step);
    Ok(plan)
}

struct Checkpoints<'a> {
    law: &'a str,
    pending: std::iter::Peekable<std::vec::IntoIter<Checkpoint>>,
    result: Evaluation,
}

impl<'a> Checkpoints<'a> {
    fn new(law: &'a str, plan: Vec<Checkpoint>) -> Self {
        Self {
            law,
            pending: plan.into_iter().peekable(),
            result: Evaluation {
                reach: BTreeMap::new(),
                violation: None,
            },
        }
    }

    fn observe(&mut self, step: usize, observation: Observation) -> bool {
        for name in observation.reached {
            *self.result.reach.entry(name).or_insert(0) += 1;
        }
        while let Some(checkpoint) = self.pending.next_if(|checkpoint| checkpoint.step == step) {
            if let Err(mut mismatch) = compare(
                self.law,
                std::slice::from_ref(&checkpoint.expected),
                std::slice::from_ref(&observation.value),
            ) {
                mismatch.step = step;
                self.result.violation = Some(Violation {
                    checkpoint: checkpoint.name,
                    mismatch,
                });
                return false;
            }
        }
        true
    }
}

fn drive_history<D: Driver>(
    law: &str,
    history: &History,
    plan: Vec<Checkpoint>,
    factory: &impl Fn() -> Result<D, String>,
    mut record: impl FnMut(&Observation),
) -> Result<Evaluation, ExecutionError> {
    let mut driver = factory().map_err(|message| ExecutionError::DriverSetup { message })?;
    let mut checkpoints = Checkpoints::new(law, plan);
    for (step, command) in history.commands.iter().enumerate() {
        let observation = driver
            .drive(command)
            .map_err(|message| ExecutionError::DriverStep { step, message })?;
        record(&observation);
        if !checkpoints.observe(step, observation) {
            break;
        }
    }
    Ok(checkpoints.result)
}

async fn drive_history_async<D: AsyncDriver>(
    law: &str,
    history: &History,
    plan: Vec<Checkpoint>,
    factory: &impl AsyncFn() -> Result<D, String>,
    mut record: impl FnMut(&Observation),
) -> Result<Evaluation, ExecutionError> {
    let mut driver = factory()
        .await
        .map_err(|message| ExecutionError::DriverSetup { message })?;
    let mut checkpoints = Checkpoints::new(law, plan);
    for (step, command) in history.commands.iter().enumerate() {
        let observation = driver
            .drive(command)
            .await
            .map_err(|message| ExecutionError::DriverStep { step, message })?;
        record(&observation);
        if !checkpoints.observe(step, observation) {
            break;
        }
    }
    Ok(checkpoints.result)
}

pub fn evaluate<D: Driver>(
    law: &str,
    history: &History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
) -> Result<Evaluation, ExecutionError> {
    drive_history(
        law,
        history,
        validated_plan(history, model(&history.commands))?,
        driver,
        |_| {},
    )
}

/// Run a synchronous model and await driver setup and commands.
pub async fn evaluate_async<D: AsyncDriver>(
    law: &str,
    history: &History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
) -> Result<Evaluation, ExecutionError> {
    evaluate_with_async_model(
        law,
        history,
        &async |commands: &[Value]| model(commands),
        driver,
    )
    .await
}

/// Await the model before setting up or driving the implementation.
pub async fn evaluate_with_async_model<D: AsyncDriver>(
    law: &str,
    history: &History,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
) -> Result<Evaluation, ExecutionError> {
    let plan = validated_plan(history, model(&history.commands).await)?;
    drive_history_async(law, history, plan, driver, |_| {}).await
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum DeterminismError {
    FirstExecution(ExecutionError),
    SecondExecution(ExecutionError),
    PlanChanged {
        index: usize,
    },
    ObservationChanged {
        step: usize,
        first: Option<Box<Observation>>,
        second: Option<Box<Observation>>,
    },
}

fn verify_plan(first: &[Checkpoint], second: &[Checkpoint]) -> Result<(), DeterminismError> {
    let index = first
        .iter()
        .zip(second)
        .position(|(first, second)| first != second)
        .or_else(|| (first.len() != second.len()).then_some(first.len().min(second.len())));
    if let Some(index) = index {
        Err(DeterminismError::PlanChanged { index })
    } else {
        Ok(())
    }
}

fn verify_observations(
    first: Vec<Observation>,
    second: Vec<Observation>,
) -> Result<(), DeterminismError> {
    if let Some(step) =
        (0..first.len().max(second.len())).find(|&step| first.get(step) != second.get(step))
    {
        return Err(DeterminismError::ObservationChanged {
            step,
            first: first.into_iter().nth(step).map(Box::new),
            second: second.into_iter().nth(step).map(Box::new),
        });
    }
    Ok(())
}

/// Run one history twice with fresh drivers and compare every executed observation.
pub fn verify_determinism<D: Driver>(
    law: &str,
    history: &History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    factory: &impl Fn() -> Result<D, String>,
) -> Result<Evaluation, DeterminismError> {
    let plan = validated_plan(history, model(&history.commands))
        .map_err(DeterminismError::FirstExecution)?;
    let mut first = Vec::new();
    let result = drive_history(law, history, plan.clone(), factory, |value| {
        first.push(value.clone())
    })
    .map_err(DeterminismError::FirstExecution)?;
    let second_plan = validated_plan(history, model(&history.commands))
        .map_err(DeterminismError::SecondExecution)?;
    verify_plan(&plan, &second_plan)?;
    let mut second = Vec::new();
    // Equal observations have the same violation as the first run.
    let _ = drive_history(law, history, second_plan, factory, |value| {
        second.push(value.clone())
    })
    .map_err(DeterminismError::SecondExecution)?;
    verify_observations(first, second)?;
    Ok(result)
}

pub async fn verify_determinism_async<D: AsyncDriver>(
    law: &str,
    history: &History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    factory: &impl AsyncFn() -> Result<D, String>,
) -> Result<Evaluation, DeterminismError> {
    verify_determinism_with_async_model(
        law,
        history,
        &async |commands: &[Value]| model(commands),
        factory,
    )
    .await
}

pub async fn verify_determinism_with_async_model<D: AsyncDriver>(
    law: &str,
    history: &History,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    factory: &impl AsyncFn() -> Result<D, String>,
) -> Result<Evaluation, DeterminismError> {
    let plan = validated_plan(history, model(&history.commands).await)
        .map_err(DeterminismError::FirstExecution)?;
    let mut first = Vec::new();
    let result = drive_history_async(law, history, plan.clone(), factory, |value| {
        first.push(value.clone())
    })
    .await
    .map_err(DeterminismError::FirstExecution)?;
    let second_plan = validated_plan(history, model(&history.commands).await)
        .map_err(DeterminismError::SecondExecution)?;
    verify_plan(&plan, &second_plan)?;
    let mut second = Vec::new();
    // Equal observations have the same violation as the first run.
    let _ = drive_history_async(law, history, second_plan, factory, |value| {
        second.push(value.clone())
    })
    .await
    .map_err(DeterminismError::SecondExecution)?;
    verify_observations(first, second)?;
    Ok(result)
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct CampaignReport {
    pub histories: usize,
    pub reach: BTreeMap<String, usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum CampaignError {
    EmptyCampaign,
    Execution {
        history: String,
        error: ExecutionError,
    },
    Violation {
        history: String,
        violation: Box<Violation>,
    },
    InsufficientReach {
        report: CampaignReport,
        missing: BTreeMap<String, usize>,
    },
}

impl CampaignReport {
    fn record(
        &mut self,
        history: &History,
        evaluation: Result<Evaluation, ExecutionError>,
    ) -> Result<(), CampaignError> {
        let evaluation = evaluation.map_err(|error| CampaignError::Execution {
            history: history.id.clone(),
            error,
        })?;
        if let Some(violation) = evaluation.violation {
            return Err(CampaignError::Violation {
                history: history.id.clone(),
                violation: Box::new(violation),
            });
        }
        self.histories += 1;
        for (name, count) in evaluation.reach {
            *self.reach.entry(name).or_insert(0) += count;
        }
        Ok(())
    }

    fn finish(self, required_reach: &BTreeMap<String, usize>) -> Result<Self, CampaignError> {
        if self.histories == 0 {
            return Err(CampaignError::EmptyCampaign);
        }
        let missing: BTreeMap<_, _> = required_reach
            .iter()
            .filter_map(|(name, required)| {
                let observed = self.reach.get(name).copied().unwrap_or(0);
                (observed < *required).then(|| (name.clone(), required - observed))
            })
            .collect();
        if missing.is_empty() {
            Ok(self)
        } else {
            Err(CampaignError::InsufficientReach {
                report: self,
                missing,
            })
        }
    }
}

pub fn run_campaign<D: Driver>(
    law: &str,
    histories: &[History],
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    required_reach: &BTreeMap<String, usize>,
) -> Result<CampaignReport, CampaignError> {
    let mut report = CampaignReport::default();
    for history in histories {
        report.record(history, evaluate(law, history, model, driver))?;
    }
    report.finish(required_reach)
}

pub async fn run_campaign_async<D: AsyncDriver>(
    law: &str,
    histories: &[History],
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    required_reach: &BTreeMap<String, usize>,
) -> Result<CampaignReport, CampaignError> {
    run_campaign_with_async_model(
        law,
        histories,
        &async |commands: &[Value]| model(commands),
        driver,
        required_reach,
    )
    .await
}

pub async fn run_campaign_with_async_model<D: AsyncDriver>(
    law: &str,
    histories: &[History],
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    required_reach: &BTreeMap<String, usize>,
) -> Result<CampaignReport, CampaignError> {
    let mut report = CampaignReport::default();
    for history in histories {
        report.record(
            history,
            evaluate_with_async_model(law, history, model, driver).await,
        )?;
    }
    report.finish(required_reach)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum CalibrationError {
    BaselineExecution(ExecutionError),
    BaselineViolation(Box<Violation>),
    MutantExecution(ExecutionError),
    MutantPassed,
    WrongWitness(Box<Violation>),
}

fn passing_baseline(result: Result<Evaluation, ExecutionError>) -> Result<(), CalibrationError> {
    let baseline = result.map_err(CalibrationError::BaselineExecution)?;
    if let Some(violation) = baseline.violation {
        Err(CalibrationError::BaselineViolation(Box::new(violation)))
    } else {
        Ok(())
    }
}

fn expected_mutant(
    result: Result<Evaluation, ExecutionError>,
    witness: &Witness,
) -> Result<Violation, CalibrationError> {
    let violation = result
        .map_err(CalibrationError::MutantExecution)?
        .violation
        .ok_or(CalibrationError::MutantPassed)?;
    if violation.witness() == *witness {
        Ok(violation)
    } else {
        Err(CalibrationError::WrongWitness(Box::new(violation)))
    }
}

pub fn calibrate<D: Driver, M: Driver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    mutant: &impl Fn() -> Result<M, String>,
) -> Result<Violation, CalibrationError> {
    passing_baseline(evaluate(law, history, model, driver))?;
    expected_mutant(evaluate(law, history, model, mutant), witness)
}

pub async fn calibrate_async<D: AsyncDriver, M: AsyncDriver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    mutant: &impl AsyncFn() -> Result<M, String>,
) -> Result<Violation, CalibrationError> {
    calibrate_with_async_model(
        law,
        history,
        witness,
        &async |commands: &[Value]| model(commands),
        driver,
        mutant,
    )
    .await
}

pub async fn calibrate_with_async_model<D: AsyncDriver, M: AsyncDriver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    mutant: &impl AsyncFn() -> Result<M, String>,
) -> Result<Violation, CalibrationError> {
    passing_baseline(evaluate_with_async_model(law, history, model, driver).await)?;
    expected_mutant(
        evaluate_with_async_model(law, history, model, mutant).await,
        witness,
    )
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayArtifact {
    pub law: String,
    pub witness: Witness,
    pub original: History,
    pub reduced: History,
    pub shrink_attempts: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ReplayError {
    Execution(ExecutionError),
    Passed,
    WrongWitness(Box<Violation>),
}

pub fn shrink<D: Driver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    budget: usize,
) -> Result<ReplayArtifact, ReplayError> {
    shrink_with(law, history, model, driver, budget, |_| Vec::new())
}

struct ShrinkSearch {
    reduced: History,
    visited: BTreeSet<String>,
    attempts: usize,
    budget: usize,
}

impl ShrinkSearch {
    fn new(history: &History, budget: usize) -> Self {
        Self {
            reduced: history.clone(),
            visited: BTreeSet::from([Value::Array(history.commands.clone()).to_string()]),
            attempts: 0,
            budget,
        }
    }

    fn candidates<'a>(
        &'a mut self,
        simplify: &'a impl Fn(&Value) -> Vec<Value>,
    ) -> impl Iterator<Item = History> + 'a {
        let count = self.reduced.commands.len();
        let chunks = std::iter::successors(Some(count.div_ceil(2)), |chunk| Some(chunk / 2))
            .take_while(|chunk| *chunk > 0);
        let reduced = &self.reduced;
        let commands = &reduced.commands;
        let deletions = chunks.flat_map(move |chunk| {
            (0..=count - chunk).map(move |start| {
                let mut commands = commands.clone();
                commands.drain(start..start + chunk);
                commands
            })
        });
        let simplifications = commands
            .iter()
            .enumerate()
            .flat_map(move |(index, command)| {
                simplify(command).into_iter().map(move |simplified| {
                    let mut commands = commands.clone();
                    commands[index] = simplified;
                    commands
                })
            });
        let remaining = self.budget - self.attempts;
        let visited = &mut self.visited;
        let attempts = &mut self.attempts;
        deletions
            .chain(simplifications)
            .filter(move |commands| visited.insert(Value::Array(commands.clone()).to_string()))
            .take(remaining)
            .map(move |commands| {
                *attempts += 1;
                History {
                    id: reduced.id.clone(),
                    seed: reduced.seed,
                    commands,
                }
            })
    }

    fn run(
        &mut self,
        simplify: &impl Fn(&Value) -> Vec<Value>,
        mut reproduces: impl FnMut(&History) -> Result<bool, ReplayError>,
    ) -> Result<(), ReplayError> {
        loop {
            let mut accepted = None;
            for candidate in self.candidates(simplify) {
                if reproduces(&candidate)? {
                    accepted = Some(candidate);
                    break;
                }
            }
            match accepted {
                Some(candidate) => self.reduced = candidate,
                None => return Ok(()),
            }
        }
    }

    async fn run_async(
        &mut self,
        simplify: &impl Fn(&Value) -> Vec<Value>,
        mut reproduces: impl AsyncFnMut(&History) -> Result<bool, ReplayError>,
    ) -> Result<(), ReplayError> {
        loop {
            let mut accepted = None;
            for candidate in self.candidates(simplify) {
                if reproduces(&candidate).await? {
                    accepted = Some(candidate);
                    break;
                }
            }
            match accepted {
                Some(candidate) => self.reduced = candidate,
                None => return Ok(()),
            }
        }
    }

    fn into_artifact(self, law: &str, witness: Witness, original: History) -> ReplayArtifact {
        ReplayArtifact {
            law: law.into(),
            witness,
            original,
            reduced: self.reduced,
            shrink_attempts: self.attempts,
        }
    }
}

fn original_witness(result: Result<Evaluation, ExecutionError>) -> Result<Witness, ReplayError> {
    let violation = result
        .map_err(ReplayError::Execution)?
        .violation
        .ok_or(ReplayError::Passed)?;
    Ok(violation.witness())
}

fn preserves_witness(
    result: Result<Evaluation, ExecutionError>,
    witness: &Witness,
) -> Result<bool, ReplayError> {
    match result {
        Ok(result) => Ok(result
            .violation
            .is_some_and(|found| found.witness() == *witness)),
        Err(
            error @ (ExecutionError::Model { .. }
            | ExecutionError::InvalidPlan { .. }
            | ExecutionError::DriverSetup { .. }),
        ) => Err(ReplayError::Execution(error)),
        Err(ExecutionError::DriverStep { .. } | ExecutionError::InvalidHistory) => Ok(false),
    }
}

pub fn shrink_with<D: Driver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    budget: usize,
    simplify: impl Fn(&Value) -> Vec<Value>,
) -> Result<ReplayArtifact, ReplayError> {
    let witness = original_witness(evaluate(law, &history, model, driver))?;
    let mut search = ShrinkSearch::new(&history, budget);
    search.run(&simplify, |candidate| {
        preserves_witness(evaluate(law, candidate, model, driver), &witness)
    })?;
    Ok(search.into_artifact(law, witness, history))
}

pub async fn shrink_async<D: AsyncDriver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    budget: usize,
) -> Result<ReplayArtifact, ReplayError> {
    shrink_with_async(law, history, model, driver, budget, |_| Vec::new()).await
}

pub async fn shrink_with_async_model<D: AsyncDriver>(
    law: &str,
    history: History,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    budget: usize,
) -> Result<ReplayArtifact, ReplayError> {
    shrink_with_async_model_and_simplifier(law, history, model, driver, budget, |_| Vec::new())
        .await
}

pub async fn shrink_with_async<D: AsyncDriver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    budget: usize,
    simplify: impl Fn(&Value) -> Vec<Value>,
) -> Result<ReplayArtifact, ReplayError> {
    shrink_with_async_model_and_simplifier(
        law,
        history,
        &async |commands: &[Value]| model(commands),
        driver,
        budget,
        simplify,
    )
    .await
}

pub async fn shrink_with_async_model_and_simplifier<D: AsyncDriver>(
    law: &str,
    history: History,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
    budget: usize,
    simplify: impl Fn(&Value) -> Vec<Value>,
) -> Result<ReplayArtifact, ReplayError> {
    let witness = original_witness(evaluate_with_async_model(law, &history, model, driver).await)?;
    let mut search = ShrinkSearch::new(&history, budget);
    search
        .run_async(&simplify, async |candidate: &History| {
            preserves_witness(
                evaluate_with_async_model(law, candidate, model, driver).await,
                &witness,
            )
        })
        .await?;
    Ok(search.into_artifact(law, witness, history))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayHistory {
    Original,
    Reduced,
}

impl ReplayHistory {
    fn select<'a>(self, original: &'a History, reduced: &'a History) -> &'a History {
        match self {
            Self::Original => original,
            Self::Reduced => reduced,
        }
    }
}

impl ReplayArtifact {
    fn verify_witness(
        &self,
        result: Result<Evaluation, ExecutionError>,
    ) -> Result<Violation, ReplayError> {
        let violation = result
            .map_err(ReplayError::Execution)?
            .violation
            .ok_or(ReplayError::Passed)?;
        if violation.witness() == self.witness {
            Ok(violation)
        } else {
            Err(ReplayError::WrongWitness(Box::new(violation)))
        }
    }
}

pub fn replay<D: Driver>(
    artifact: &ReplayArtifact,
    history: ReplayHistory,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
) -> Result<Violation, ReplayError> {
    artifact.verify_witness(evaluate(
        &artifact.law,
        history.select(&artifact.original, &artifact.reduced),
        model,
        driver,
    ))
}

pub async fn replay_async<D: AsyncDriver>(
    artifact: &ReplayArtifact,
    history: ReplayHistory,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
) -> Result<Violation, ReplayError> {
    replay_with_async_model(
        artifact,
        history,
        &async |commands: &[Value]| model(commands),
        driver,
    )
    .await
}

pub async fn replay_with_async_model<D: AsyncDriver>(
    artifact: &ReplayArtifact,
    history: ReplayHistory,
    model: &impl AsyncFn(&[Value]) -> ModelPlan,
    driver: &impl AsyncFn() -> Result<D, String>,
) -> Result<Violation, ReplayError> {
    artifact.verify_witness(
        evaluate_with_async_model(
            &artifact.law,
            history.select(&artifact.original, &artifact.reduced),
            model,
            driver,
        )
        .await,
    )
}
