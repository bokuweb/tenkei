use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    num::NonZeroUsize,
};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Mutant, rerun::Sources};

type Failure = Box<dyn Error>;

#[derive(Default)]
pub(super) struct Options {
    pub only: Vec<String>,
    pub sample: Option<Sampling>,
    pub diff_base: Option<String>,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct Sampling {
    pub per_file: NonZeroUsize,
    pub seed: u64,
}

impl Options {
    pub fn new(
        only: Vec<String>,
        per_file: Option<NonZeroUsize>,
        seed: Option<u64>,
        diff_base: Option<String>,
    ) -> Result<Self, Failure> {
        if seed.is_some() && per_file.is_none() {
            return Err("--sample-seed requires --sample".into());
        }
        Ok(Self {
            only,
            diff_base,
            sample: per_file.map(|per_file| Sampling {
                per_file,
                seed: seed.unwrap_or(20_251_102),
            }),
        })
    }

    pub fn is_active(&self) -> bool {
        !self.only.is_empty() || self.sample.is_some() || self.diff_base.is_some()
    }
}

struct Candidate<'a> {
    mutant: &'a Mutant,
    id: String,
    key: String,
}

pub(super) struct Inventory<'a> {
    candidates: Vec<Candidate<'a>>,
}

impl<'a> Inventory<'a> {
    pub fn new(
        candidates: impl IntoIterator<Item = &'a Mutant>,
        sources: &Sources,
    ) -> Result<Self, Failure> {
        let mut counts = BTreeMap::new();
        let candidates = candidates
            .into_iter()
            .map(|mutant| {
                let file = &mutant.file;
                let count = counts.entry(file).or_insert(0);
                *count += 1;
                Ok(Candidate {
                    mutant,
                    id: format!("{file}:M{count}"),
                    key: sources.candidate_key(mutant)?,
                })
            })
            .collect::<Result<_, Failure>>()?;
        Ok(Self { candidates })
    }

    fn find(&self, name: &str) -> Result<Option<&Candidate<'a>>, Failure> {
        let mut matches = self.candidates.iter().filter(|candidate| {
            [
                candidate.id.as_str(),
                &candidate.key,
                &candidate.mutant.name,
            ]
            .contains(&name)
        });
        let candidate = matches.next();
        if matches.next().is_some() {
            return Err(format!(
                "ambiguous --only candidate {name:?}; use its reported id or exact name"
            )
            .into());
        }
        Ok(candidate)
    }

    pub fn select(
        &self,
        options: &Options,
        prior: Option<BTreeSet<Mutant>>,
    ) -> Result<BTreeSet<Mutant>, Failure> {
        let selected = match prior {
            None if options.only.is_empty() => self
                .candidates
                .iter()
                .map(|candidate| candidate.mutant.clone())
                .collect(),
            prior => {
                let mut selected = prior.unwrap_or_default();
                for value in &options.only {
                    if let Some(candidate) = self.find(value)? {
                        selected.insert(candidate.mutant.clone());
                    } else {
                        for name in value.split(',').map(str::trim) {
                            let candidate = self.find(name)?.ok_or_else(|| {
                                format!("--only candidate {name:?} was not found within current ownership")
                            })?;
                            selected.insert(candidate.mutant.clone());
                        }
                    }
                }
                selected
            }
        };
        let Some(sampling) = options.sample else {
            return Ok(selected);
        };

        let mut files = BTreeMap::<_, Vec<_>>::new();
        for candidate in &self.candidates {
            if selected.contains(candidate.mutant) {
                files
                    .entry(&candidate.mutant.file)
                    .or_default()
                    .push(candidate);
            }
        }
        Ok(files
            .into_values()
            .flat_map(|mut candidates| {
                candidates.sort_by_cached_key(|candidate| {
                    let mut hash = Sha256::new();
                    hash.update(sampling.seed.to_le_bytes());
                    hash.update(candidate.key.as_bytes());
                    hash.update(candidate.id.as_bytes());
                    hash.finalize()
                });
                candidates
                    .into_iter()
                    .take(sampling.per_file.get())
                    .map(|candidate| candidate.mutant.clone())
            })
            .collect())
    }

    pub fn report(&self, selection: Option<&BTreeSet<Mutant>>, options: &Options) -> Report {
        Report {
            total: self.candidates.len(),
            selected: selection.map_or(self.candidates.len(), BTreeSet::len),
            partial: selection.is_some(),
            sampling: options.sample,
            diff_base: None,
            candidates: self
                .candidates
                .iter()
                .map(|candidate| CandidateReport {
                    id: candidate.id.clone(),
                    key: candidate.key.clone(),
                    name: candidate.mutant.name.clone(),
                    selected: selection.is_none_or(|selected| selected.contains(candidate.mutant)),
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct Report {
    total: usize,
    selected: usize,
    partial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    sampling: Option<Sampling>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_base: Option<String>,
    candidates: Vec<CandidateReport>,
}

#[derive(Serialize)]
struct CandidateReport {
    id: String,
    key: String,
    name: String,
    selected: bool,
}
