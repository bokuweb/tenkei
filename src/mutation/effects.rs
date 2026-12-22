use serde::Serialize;
use std::collections::BTreeMap;

/// Compare ordered callback tokens. Repeated tokens represent repeated calls.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectDifference {
    /// First mismatched position, or the end of the shorter trace.
    pub first: usize,
    /// Counts include multiplicities. A replacement contributes to both.
    pub missing: usize,
    pub extra: usize,
}

impl EffectDifference {
    /// None for identical traces. Two zero counts indicate a pure reordering.
    pub fn between<T: Ord>(expected: &[T], actual: &[T]) -> Option<Self> {
        let first = expected
            .iter()
            .zip(actual)
            .position(|(a, b)| a != b)
            .unwrap_or(expected.len().min(actual.len()));
        if first == expected.len() && first == actual.len() {
            return None;
        }
        let mut remaining = BTreeMap::new();
        for token in &expected[first..] {
            *remaining.entry(token).or_insert(0usize) += 1;
        }
        let mut missing = expected.len() - first;
        let mut extra = 0;
        for token in &actual[first..] {
            if let Some(count) = remaining.get_mut(token).filter(|n| **n > 0) {
                *count -= 1;
                missing -= 1;
            } else {
                extra += 1;
            }
        }
        Some(Self {
            first,
            missing,
            extra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_every_pair_of_binary_traces_up_to_length_five() {
        let traces: Vec<Vec<u8>> = (1u32..64)
            .map(|bits| (0..bits.ilog2()).map(|n| ((bits >> n) & 1) as u8).collect())
            .collect();
        for a in &traces {
            for b in &traces {
                let diff = EffectDifference::between(a, b);
                if a == b {
                    assert_eq!(diff, None);
                    continue;
                }
                let count = |xs: &[u8], value| xs.iter().filter(|&&x| x == value).count();
                let common: usize = (0..=1).map(|v| count(a, v).min(count(b, v))).sum();
                let first = (0..a.len().max(b.len()))
                    .find(|&i| a.get(i) != b.get(i))
                    .unwrap();
                assert_eq!(
                    diff,
                    Some(EffectDifference {
                        first,
                        missing: a.len() - common,
                        extra: b.len() - common,
                    })
                );
            }
        }
    }
}
