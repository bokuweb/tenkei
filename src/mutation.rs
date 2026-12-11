//! Runtime mutation sites with explicitly supplied original and replacement behavior.

use std::{cmp::Ordering, collections::BTreeMap};

use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SiteCount {
    pub evaluations: u64,
    pub infections: u64,
    pub original_true: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comparison {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
    NotEqual,
}

impl Comparison {
    fn alternate(self) -> Self {
        match self {
            Self::Less => Self::LessEqual,
            Self::LessEqual => Self::Less,
            Self::Greater => Self::GreaterEqual,
            Self::GreaterEqual => Self::Greater,
            Self::Equal => Self::NotEqual,
            Self::NotEqual => Self::Equal,
        }
    }

    fn matches(self, ordering: Option<Ordering>) -> bool {
        match self {
            Self::Less => ordering == Some(Ordering::Less),
            Self::LessEqual => matches!(ordering, Some(Ordering::Less | Ordering::Equal)),
            Self::Greater => ordering == Some(Ordering::Greater),
            Self::GreaterEqual => matches!(ordering, Some(Ordering::Greater | Ordering::Equal)),
            Self::Equal => ordering == Some(Ordering::Equal),
            Self::NotEqual => ordering != Some(Ordering::Equal),
        }
    }
}

#[derive(Default)]
pub struct MutationSwitch {
    active: Option<String>,
    counts: BTreeMap<String, SiteCount>,
}

impl MutationSwitch {
    /// An inactive switch measures clean execution. Each active run applies one named mutation.
    pub fn new(active: Option<String>) -> Self {
        Self {
            active,
            counts: BTreeMap::new(),
        }
    }

    /// Measure a Boolean decision and return the selected branch value.
    pub fn choose(&mut self, site: &str, original: bool, replacement: bool) -> bool {
        let count = self.counts.entry(site.into()).or_default();
        count.evaluations += 1;
        count.infections += u64::from(original != replacement);
        count.original_true += u64::from(original);
        if self.active.as_deref() == Some(site) {
            replacement
        } else {
            original
        }
    }

    /// Compare one ordering and try its boundary or equality counterpart.
    /// Pass `None` for unordered operands, such as a floating-point NaN.
    pub fn compare(
        &mut self,
        site: &str,
        operator: Comparison,
        ordering: Option<Ordering>,
    ) -> bool {
        self.choose(
            site,
            operator.matches(ordering),
            operator.alternate().matches(ordering),
        )
    }

    pub fn count(&self, site: &str) -> Option<SiteCount> {
        self.counts.get(site).copied()
    }
}
