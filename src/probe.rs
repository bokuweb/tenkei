use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ProbeControl {
    #[default]
    Natural,
    Omit(String),
    Force {
        name: String,
        entered: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProbeCount {
    pub evaluations: u64,
    pub entries: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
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
