use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Mismatch, compare};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub step: usize,
    pub name: String,
    pub expected: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, PartialEq, Eq)]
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

#[derive(Debug, PartialEq, Eq)]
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

#[derive(Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub reach: BTreeMap<String, usize>,
    pub violation: Option<Violation>,
}

pub fn evaluate<D: Driver>(
    law: &str,
    history: &History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
) -> Result<Evaluation, ExecutionError> {
    let mut plan = model(&history.commands)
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

    let mut driver = driver().map_err(|message| ExecutionError::DriverSetup { message })?;
    let mut reach = BTreeMap::new();
    let mut checkpoints = plan.into_iter().peekable();
    for (step, command) in history.commands.iter().enumerate() {
        let observation = driver
            .drive(command)
            .map_err(|message| ExecutionError::DriverStep { step, message })?;
        for name in observation.reached {
            *reach.entry(name).or_insert(0) += 1;
        }
        while checkpoints
            .peek()
            .is_some_and(|checkpoint| checkpoint.step == step)
        {
            let checkpoint = checkpoints.next().expect("peeked checkpoint");
            if let Err(mut mismatch) = compare(
                law,
                std::slice::from_ref(&checkpoint.expected),
                std::slice::from_ref(&observation.value),
            ) {
                mismatch.step = step;
                return Ok(Evaluation {
                    reach,
                    violation: Some(Violation {
                        checkpoint: checkpoint.name,
                        mismatch,
                    }),
                });
            }
        }
    }
    Ok(Evaluation {
        reach,
        violation: None,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CampaignReport {
    pub histories: usize,
    pub reach: BTreeMap<String, usize>,
}

#[derive(Debug, PartialEq, Eq)]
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

pub fn run_campaign<D: Driver>(
    law: &str,
    histories: &[History],
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    required_reach: &BTreeMap<String, usize>,
) -> Result<CampaignReport, CampaignError> {
    if histories.is_empty() {
        return Err(CampaignError::EmptyCampaign);
    }
    let mut report = CampaignReport::default();
    for history in histories {
        let evaluation =
            evaluate(law, history, model, driver).map_err(|error| CampaignError::Execution {
                history: history.id.clone(),
                error,
            })?;
        if let Some(violation) = evaluation.violation {
            return Err(CampaignError::Violation {
                history: history.id.clone(),
                violation: Box::new(violation),
            });
        }
        report.histories += 1;
        for (name, count) in evaluation.reach {
            *report.reach.entry(name).or_insert(0) += count;
        }
    }
    let missing: BTreeMap<_, _> = required_reach
        .iter()
        .filter_map(|(name, required)| {
            let observed = report.reach.get(name).copied().unwrap_or(0);
            (observed < *required).then(|| (name.clone(), required - observed))
        })
        .collect();
    if missing.is_empty() {
        Ok(report)
    } else {
        Err(CampaignError::InsufficientReach { report, missing })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CalibrationError {
    BaselineExecution(ExecutionError),
    BaselineViolation(Box<Violation>),
    MutantExecution(ExecutionError),
    MutantPassed,
    WrongWitness(Box<Violation>),
}

pub fn calibrate<D: Driver, M: Driver>(
    law: &str,
    history: &History,
    witness: &Witness,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    mutant: &impl Fn() -> Result<M, String>,
) -> Result<Violation, CalibrationError> {
    let baseline =
        evaluate(law, history, model, driver).map_err(CalibrationError::BaselineExecution)?;
    if let Some(violation) = baseline.violation {
        return Err(CalibrationError::BaselineViolation(Box::new(violation)));
    }
    let evaluation =
        evaluate(law, history, model, mutant).map_err(CalibrationError::MutantExecution)?;
    let violation = evaluation.violation.ok_or(CalibrationError::MutantPassed)?;
    if violation.witness() == *witness {
        Ok(violation)
    } else {
        Err(CalibrationError::WrongWitness(Box::new(violation)))
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayArtifact {
    pub law: String,
    pub witness: Witness,
    pub original: History,
    pub reduced: History,
    pub shrink_attempts: usize,
}

#[derive(Debug, PartialEq, Eq)]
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

pub fn shrink_with<D: Driver>(
    law: &str,
    history: History,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
    budget: usize,
    simplify: impl Fn(&Value) -> Vec<Value>,
) -> Result<ReplayArtifact, ReplayError> {
    let violation = evaluate(law, &history, model, driver)
        .map_err(ReplayError::Execution)?
        .violation
        .ok_or(ReplayError::Passed)?;
    let witness = violation.witness();
    let mut reduced = history.clone();
    let mut attempts = 0;
    let mut visited =
        BTreeSet::from([serde_json::Value::Array(reduced.commands.clone()).to_string()]);
    while attempts < budget {
        let count = reduced.commands.len();
        let chunks = std::iter::successors(Some(count.div_ceil(2)), |chunk| Some(chunk / 2))
            .take_while(|chunk| *chunk > 0);
        let commands = &reduced.commands;
        let deletions = chunks.flat_map(|chunk| {
            (0..=count - chunk).map(move |start| {
                let mut commands = commands.clone();
                commands.drain(start..start + chunk);
                commands
            })
        });
        let simplifications = reduced
            .commands
            .iter()
            .enumerate()
            .flat_map(|(index, command)| {
                simplify(command).into_iter().map(move |simplified| {
                    let mut commands = commands.clone();
                    commands[index] = simplified;
                    commands
                })
            });
        let mut accepted = None;
        for commands in deletions.chain(simplifications) {
            if !visited.insert(serde_json::Value::Array(commands.clone()).to_string()) {
                continue;
            }
            attempts += 1;
            let candidate = History {
                id: reduced.id.clone(),
                seed: reduced.seed,
                commands,
            };
            match evaluate(law, &candidate, model, driver) {
                Ok(result)
                    if result
                        .violation
                        .as_ref()
                        .is_some_and(|found| found.witness() == witness) =>
                {
                    accepted = Some(candidate);
                    break;
                }
                Err(
                    error @ (ExecutionError::Model { .. }
                    | ExecutionError::InvalidPlan { .. }
                    | ExecutionError::DriverSetup { .. }),
                ) => {
                    return Err(ReplayError::Execution(error));
                }
                _ => {}
            }
            if attempts == budget {
                break;
            }
        }
        match accepted {
            Some(candidate) => reduced = candidate,
            None => break,
        }
    }
    Ok(ReplayArtifact {
        law: law.into(),
        witness,
        original: history,
        reduced,
        shrink_attempts: attempts,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayHistory {
    Original,
    Reduced,
}

pub fn replay<D: Driver>(
    artifact: &ReplayArtifact,
    history: ReplayHistory,
    model: &impl Fn(&[Value]) -> ModelPlan,
    driver: &impl Fn() -> Result<D, String>,
) -> Result<Violation, ReplayError> {
    let history = match history {
        ReplayHistory::Original => &artifact.original,
        ReplayHistory::Reduced => &artifact.reduced,
    };
    let evaluation =
        evaluate(&artifact.law, history, model, driver).map_err(ReplayError::Execution)?;
    let violation = evaluation.violation.ok_or(ReplayError::Passed)?;
    if violation.witness() == artifact.witness {
        Ok(violation)
    } else {
        Err(ReplayError::WrongWitness(Box::new(violation)))
    }
}
