use std::collections::BTreeMap;

/// Number equal sites before filtering the mutation plan. Counts belong to a
/// single source traversal and never depend on the selected subset.
#[derive(Default)]
pub struct OracleKeyIndex(BTreeMap<String, usize>);

impl OracleKeyIndex {
    pub fn next(
        &mut self,
        source: &str,
        owner: Option<&str>,
        operator: &str,
        anchor: &str,
    ) -> String {
        let owner = owner.unwrap_or("<module>");
        let base = format!("{source}#{owner}:{operator}:{anchor}");
        let ordinal = self.0.entry(base.clone()).or_default();
        *ordinal += 1;
        if *ordinal == 1 {
            base
        } else {
            format!("{base}~{ordinal}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_only_equal_sites_in_the_same_scope() {
        let mut index = OracleKeyIndex::default();
        let mut key = |owner, op| index.next("src/値.ts", owner, op, "return x < 1 ;");
        let first = key(Some("Box.#valid"), "binary-swap");
        assert_eq!(first, "src/値.ts#Box.#valid:binary-swap:return x < 1 ;");
        assert_eq!(
            key(None, "binary-swap"),
            "src/値.ts#<module>:binary-swap:return x < 1 ;"
        );
        assert!(!key(Some("Box.#valid"), "return-undefined").ends_with("~2"));
        for n in 2..=12 {
            assert_eq!(
                key(Some("Box.#valid"), "binary-swap"),
                format!("{first}~{n}")
            );
        }
    }
}
