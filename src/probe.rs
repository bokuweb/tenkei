use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ProbeControl {
    #[default]
    Natural,
    Omit(String),
    Force {
        name: String,
        entered: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ProbeCount {
    pub evaluations: u64,
    pub entries: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ReachMismatch {
    Missing {
        name: String,
        expected: bool,
    },
    WrongEntry {
        name: String,
        expected: bool,
        observed: bool,
    },
}

pub struct Probes {
    control: ProbeControl,
    counts: BTreeMap<String, ProbeCount>,
}

impl Probes {
    pub fn new(control: ProbeControl) -> Self {
        Self {
            control,
            counts: BTreeMap::new(),
        }
    }

    pub fn record(&mut self, name: &str, entered: bool) {
        let entered = match &self.control {
            ProbeControl::Omit(target) if target == name => return,
            ProbeControl::Force {
                name: target,
                entered,
            } if target == name => *entered,
            _ => entered,
        };
        let count = self.counts.entry(name.to_owned()).or_default();
        count.evaluations += 1;
        count.entries += u64::from(entered);
    }

    pub fn count(&self, name: &str) -> Option<ProbeCount> {
        self.counts.get(name).copied()
    }

    pub fn compare(&self, expected: &BTreeMap<String, bool>) -> Result<(), ReachMismatch> {
        for (name, &expected) in expected {
            let count = self.count(name).ok_or_else(|| ReachMismatch::Missing {
                name: name.clone(),
                expected,
            })?;
            let observed = count.entries != 0;
            if expected != observed {
                return Err(ReachMismatch::WrongEntry {
                    name: name.clone(),
                    expected,
                    observed,
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkBound(u32);

impl WorkBound {
    pub fn from_hundredths(maximum: u32) -> Option<Self> {
        (maximum >= 100).then_some(Self(maximum))
    }

    pub fn check(self, baseline: u64, observed: u64) -> Result<(), WorkViolation> {
        if u128::from(observed) * 100 > u128::from(baseline) * u128::from(self.0) {
            Err(WorkViolation {
                ratio_hundredths: self.0,
                baseline,
                observed,
            })
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkViolation {
    pub ratio_hundredths: u32,
    pub baseline: u64,
    pub observed: u64,
}

/// One instrumented execution. Counts are comparable only on the same replay.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkSample {
    pub id: String,
    pub example: WorkReplay,
    pub clocked: bool,
    pub ratio: f64,
    pub count: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkReplay {
    pub seed: i64,
    pub path: String,
    pub route: String,
    pub unit: Option<String>,
    pub project: Option<String>,
}

/// Return violating indices, or None for incomplete or misaligned evidence.
/// Never credit a matching prefix when execution diverged later.
pub fn work_violations(clean: &[WorkSample], active: &[WorkSample]) -> Option<Vec<usize>> {
    if clean.len() != active.len() {
        return None;
    }
    let mut failures = Vec::new();
    for (index, (before, after)) in clean.iter().zip(active).enumerate() {
        let ratio = before.ratio;
        if before.id != after.id
            || before.example != after.example
            || ratio != after.ratio
            || !ratio.is_finite()
            || ratio < 1.0
        {
            return None;
        }
        if before.clocked || after.clocked {
            continue;
        }
        let scaled = (ratio * 100.0).round() as u32;
        let exceeded = if f64::from(scaled) / 100.0 == ratio {
            WorkBound::from_hundredths(scaled)?
                .check(before.count, after.count)
                .is_err()
        } else {
            after.count as f64 > before.count as f64 * ratio
        };
        if exceeded {
            failures.push(index);
        }
    }
    Some(failures)
}

#[cfg(test)]
mod work_tests {
    use super::*;

    fn sample(path: &str, count: u64) -> WorkSample {
        WorkSample {
            id: "sum".into(),
            ratio: 1.5,
            count,
            clocked: false,
            example: WorkReplay {
                seed: 42,
                path: path.into(),
                route: "fixed history".into(),
                unit: None,
                project: Some("a".into()),
            },
        }
    }

    #[test]
    fn reject_partial_or_cross_project_evidence() {
        let clean = [sample("0", 2), sample("1", 2)];
        let mut active = [sample("0", 4), sample("1", 3)];
        assert_eq!(work_violations(&clean, &active), Some(vec![0]));
        assert_eq!(work_violations(&clean, &active[..1]), None);
        active.swap(0, 1);
        assert_eq!(work_violations(&clean, &active), None);
        active.swap(0, 1);
        active[1].example.project = Some("b".into());
        assert_eq!(work_violations(&clean, &active), None);
    }

    #[test]
    fn clock_and_precision_boundaries() {
        let mut clean = sample("0", 0);
        let mut active = sample("0", 1);
        assert_eq!(
            work_violations(&[clean.clone()], &[active.clone()]),
            Some(vec![0])
        );
        active.clocked = true;
        assert_eq!(
            work_violations(&[clean.clone()], &[active.clone()]),
            Some(vec![])
        );
        active.clocked = false;
        clean.count = u64::MAX - 1;
        active.count = u64::MAX;
        clean.ratio = 1.0;
        active.ratio = 1.0;
        assert_eq!(work_violations(&[clean], &[active]), Some(vec![0]));
    }
}
