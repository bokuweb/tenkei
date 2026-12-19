use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use wasm_bindgen::prelude::*;

#[derive(Deserialize)]
struct Replay {
    path: String,
    unit: Option<String>,
}

#[derive(Deserialize)]
struct Construction {
    name: String,
    drawn: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Source {
    Enumerated {
        count: u32,
    },
    Generated {
        runs: u32,
        multiplier: u32,
        seeds: Vec<i64>,
        fixed: Vec<String>,
        bases: u32,
        constructed: Vec<Construction>,
        #[serde(default)]
        constructed_first: bool,
    },
}

#[derive(Clone, Serialize)]
struct Batch {
    start: u32,
    end: u32,
    seed: i64,
    route: &'static str,
    unit: Option<String>,
    construction: Option<usize>,
    sample: Option<i32>,
    shrink: Vec<u32>,
}

impl Batch {
    fn new(seed: i64, route: &'static str, end: u32, unit: Option<String>) -> Self {
        Self {
            start: 0,
            end,
            seed,
            route,
            unit,
            construction: None,
            sample: (route == "random seed").then_some(seed as i32),
            shrink: vec![],
        }
    }
}

#[wasm_bindgen]
pub struct HistoryPlan {
    batches: Box<dyn Iterator<Item = Batch>>,
}

#[wasm_bindgen]
impl HistoryPlan {
    #[wasm_bindgen(constructor)]
    pub fn new(input: &str) -> Result<Self, JsError> {
        #[derive(Deserialize)]
        struct Input {
            seed: i64,
            source: Source,
            replay: Option<Replay>,
        }
        let Input {
            seed,
            source,
            replay,
        } = serde_json::from_str(input)?;
        let mut initial = vec![];
        let mut random = vec![];
        let mut fixed_seeds = vec![];
        const MAX_SAFE: u64 = (1 << 53) - 1;
        if seed.unsigned_abs() > MAX_SAFE {
            return Err(JsError::new("Invalid campaign seed"));
        }
        match source {
            Source::Enumerated { count } => {
                if count == 0 {
                    return Err(JsError::new(
                        "An enumerated source requires at least one history",
                    ));
                }
                initial.push(Batch::new(seed, "case", count, None));
            }
            Source::Generated {
                runs,
                multiplier,
                seeds,
                fixed,
                bases,
                constructed,
                constructed_first,
            } => {
                if seeds.iter().any(|s| s.unsigned_abs() > MAX_SAFE) {
                    return Err(JsError::new("Invalid fixed seed"));
                }
                fixed_seeds = seeds;
                let mut names = BTreeSet::new();
                for (i, name) in fixed.into_iter().enumerate() {
                    if name.trim().is_empty() || !names.insert(name.clone()) {
                        return Err(JsError::new(&format!("Invalid fixed history {name}")));
                    }
                    let mut batch = Batch::new(
                        seed,
                        "fixed history",
                        i as u32 + 1,
                        Some(format!("fixed history: {name}")),
                    );
                    batch.start = i as u32;
                    initial.push(batch);
                }
                let runs = runs
                    .checked_mul(multiplier)
                    .filter(|&n| n > 0)
                    .ok_or_else(|| {
                        JsError::new("Expected a positive oracle run count within u32")
                    })?;
                random.push((
                    runs,
                    Batch::new(
                        seed,
                        "random seed",
                        runs,
                        Some("random seed: generated".into()),
                    ),
                ));
                names.clear();
                names.insert("generated".into());
                for (i, Construction { name, drawn }) in constructed.into_iter().enumerate() {
                    if name.trim().is_empty() {
                        return Err(JsError::new("Empty construction name"));
                    }
                    if !names.insert(name.clone()) {
                        return Err(JsError::new(&format!("Duplicate construction {name}")));
                    }
                    let end = bases
                        .checked_add(drawn)
                        .filter(|_| bases > 0)
                        .ok_or_else(|| JsError::new("Invalid constructed history budget"))?;
                    let mut batch = Batch::new(
                        seed,
                        "random seed",
                        end,
                        Some(format!("random seed: {name}")),
                    );
                    batch.construction = Some(i);
                    batch.sample = Some((seed as i32).wrapping_add(i as i32));
                    random.push((bases, batch));
                }
                if constructed_first {
                    random.rotate_left(1);
                }
            }
        }
        if let Some(replay) = replay {
            let mut path = replay.path.split(':').map(str::parse::<u32>);
            let index = path.next().unwrap()?;
            let mut batch = initial
                .into_iter()
                .chain(random.into_iter().map(|(_, b)| b))
                .find(|b| b.unit == replay.unit && (b.start..b.end).contains(&index))
                .ok_or_else(|| JsError::new("Replay does not select a history"))?;
            batch.start = index;
            batch.end = index + 1;
            batch.shrink = path.collect::<Result<_, _>>()?;
            if batch.sample.is_some() {
                batch.route = "fixed history";
            } else if !batch.shrink.is_empty() {
                return Err(JsError::new(
                    "Replay cannot shrink a fixed or enumerated history",
                ));
            }
            return Ok(Self {
                batches: Box::new(std::iter::once(batch)),
            });
        }
        let campaign = random.clone().into_iter().map(|(_, b)| b);
        let fixed = fixed_seeds.into_iter().flat_map(move |seed| {
            random.clone().into_iter().flat_map(move |(bases, batch)| {
                let mut fixed = batch.clone();
                fixed.end = bases;
                fixed.route = "fixed seed";
                fixed.seed = seed;
                fixed.sample =
                    Some((seed as i32).wrapping_add(batch.construction.unwrap_or(0) as i32));
                let drawn_from_campaign = (bases < batch.end).then_some(Batch {
                    start: bases,
                    ..batch
                });
                std::iter::once(fixed).chain(drawn_from_campaign)
            })
        });
        Ok(Self {
            batches: Box::new(initial.into_iter().chain(fixed).chain(campaign)),
        })
    }

    #[wasm_bindgen(js_name = nextBatch)]
    pub fn next_batch(&mut self) -> Result<Option<String>, JsError> {
        Ok(self
            .batches
            .next()
            .map(|b| serde_json::to_string(&b))
            .transpose()?)
    }
}
