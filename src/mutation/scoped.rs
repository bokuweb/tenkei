use std::cell::RefCell;

use super::{Comparison, MutationSwitch};

thread_local! {
    static CURRENT: RefCell<Option<MutationSwitch>> = const { RefCell::new(None) };
}

struct RestoreSwitch(Option<MutationSwitch>);

impl Drop for RestoreSwitch {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

/// Run synchronous code with a switch and return its recorded counts.
///
/// Nested calls temporarily install their own switches. The scope is local to
/// the calling thread, and the previous switch is restored during unwinding.
/// A future returned by `run` will be polled outside the scope.
pub fn with_mutation_switch<R>(
    switch: MutationSwitch,
    run: impl FnOnce() -> R,
) -> (R, MutationSwitch) {
    let restore = RestoreSwitch(CURRENT.replace(Some(switch)));
    let value = run();
    let switch = CURRENT.take().expect("scoped switch is installed");
    drop(restore);
    (value, switch)
}

/// Measure one synchronous, clock-independent observation route.
///
/// Use the returned switch to record the route's completed observations. A
/// runtime-gap child can supply a live limit for this route. Above that limit the
/// child records a cutoff receipt and exits without completing the observation.
#[cfg(not(target_arch = "wasm32"))]
pub fn with_bounded_mutation_switch<R>(
    mut switch: MutationSwitch,
    key: &crate::evidence::ObservationRoute,
    run: impl FnOnce() -> R,
) -> std::io::Result<(R, MutationSwitch)> {
    use super::CallPlan;

    match std::env::var_os(super::CALL_BUDGET_ENV) {
        Some(path) => {
            let plan: CallPlan = serde_json::from_reader(std::fs::File::open(&path)?)?;
            match plan {
                CallPlan::Route(budgets) => {
                    let mut matches = budgets.into_iter().filter(|budget| &budget.key == key);
                    let selected = matches.next();
                    if matches.next().is_some() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "duplicate call budget for the same observation route",
                        ));
                    }
                    switch.enable_call_budget(key.clone(), selected)?;
                }
                CallPlan::Test(budget) if budget.law == key.law && budget.test == key.test => {
                    switch
                        .enable_test_call_budget(key.clone(), &test_meter(path.into(), budget)?)?;
                }
                CallPlan::Test(_) => switch.enable_call_budget(key.clone(), None)?,
            }
        }
        None => switch.enable_call_budget(key.clone(), None)?,
    }
    Ok(with_mutation_switch(switch, run))
}

#[cfg(not(target_arch = "wasm32"))]
fn test_meter(
    path: std::path::PathBuf,
    budget: super::TestCallBudget,
) -> std::io::Result<super::TestCallMeter> {
    use std::collections::btree_map::Entry;
    use std::{
        collections::BTreeMap,
        sync::{Mutex, OnceLock},
    };

    static METERS: OnceLock<Mutex<BTreeMap<std::path::PathBuf, super::TestCallMeter>>> =
        OnceLock::new();
    let mut meters = METERS
        .get_or_init(Mutex::default)
        .lock()
        .expect("test meter registry was poisoned");
    match meters.entry(path) {
        Entry::Occupied(entry) if entry.get().grant() == &budget => Ok(entry.get().clone()),
        Entry::Occupied(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "test call budget changed after metering started",
        )),
        Entry::Vacant(entry) => Ok(entry.insert(super::TestCallMeter::new(budget)?).clone()),
    }
}

mod private {
    pub trait Sealed {}
}

/// Primitive scalars whose comparison operators agree with `partial_cmp`.
pub trait PrimitiveComparison: private::Sealed + Copy + PartialOrd {}

macro_rules! primitive_comparisons {
    ($($scalar:ty),+ $(,)?) => {
        $(
            impl private::Sealed for $scalar {}
            impl PrimitiveComparison for $scalar {}
        )+
    };
}

primitive_comparisons!(
    bool, char, i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize, f32, f64,
);

/// Apply an instrumented comparison to two already evaluated operands.
///
/// Without an installed switch, this returns the original comparison result.
pub fn compare_scoped<T: PrimitiveComparison>(
    site: &str,
    comparison: Comparison,
    left: T,
    right: T,
) -> bool {
    let ordering = left.partial_cmp(&right);
    CURRENT.with_borrow_mut(|current| match current {
        Some(switch) => switch.compare(site, comparison, ordering),
        None => comparison.matches(ordering),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::SiteCount;

    #[test]
    fn counts_only_scoped_comparisons_and_applies_the_selected_site() {
        assert!(compare_scoped("id", Comparison::Equal, 4, 4));
        let (outcomes, measured) =
            with_mutation_switch(MutationSwitch::new(Some("id".into())), || {
                [
                    compare_scoped("id", Comparison::Equal, 4, 4),
                    compare_scoped("id", Comparison::Equal, 4, 5),
                    compare_scoped("other", Comparison::Less, 4, 4),
                ]
            });
        assert_eq!(outcomes, [false, true, false]);
        assert_eq!(
            measured.count("id"),
            Some(SiteCount {
                evaluations: 2,
                infections: 2,
                original_true: 1,
            })
        );
        assert_eq!(measured.count("other").unwrap().infections, 1);
        assert!(compare_scoped("id", Comparison::Equal, 4, 4));
    }

    #[test]
    fn primitive_float_comparisons_preserve_unordered_values_and_signed_zero() {
        for (operator, expected) in [
            (Comparison::Less, false),
            (Comparison::LessEqual, false),
            (Comparison::Greater, false),
            (Comparison::GreaterEqual, false),
            (Comparison::Equal, false),
            (Comparison::NotEqual, true),
        ] {
            assert_eq!(compare_scoped("float", operator, f64::NAN, 1.0), expected);
        }
        assert!(compare_scoped("float", Comparison::Equal, -0.0, 0.0));
        assert!(!compare_scoped("float", Comparison::Less, -0.0, 0.0));
    }

    #[test]
    fn operands_use_values_before_right_side_effects() {
        let mut value = 1;
        assert!(!compare_scoped("value", Comparison::Equal, value, {
            value = 2;
            value
        }));
        assert_eq!(value, 2);

        #[repr(C, packed)]
        struct Packed {
            tag: u8,
            value: u32,
        }
        let packed = Packed { tag: 0, value: 1 };
        assert!(compare_scoped("field", Comparison::Equal, packed.value, 1));
    }

    #[test]
    fn a_thread_without_a_scope_uses_the_original_comparison() {
        let (_, outer) = with_mutation_switch(MutationSwitch::new(Some("id".into())), || {
            let child_outcome =
                std::thread::spawn(|| compare_scoped("id", Comparison::Equal, 1, 1));
            assert!(child_outcome.join().unwrap());
            assert!(!compare_scoped("id", Comparison::Equal, 1, 1));
        });
        assert_eq!(outer.count("id").unwrap().evaluations, 1);
    }

    #[test]
    fn nested_scopes_restore_the_outer_switch_even_when_a_run_panics() {
        let (_, outer) = with_mutation_switch(MutationSwitch::new(Some("id".into())), || {
            let (clean, inner) = with_mutation_switch(MutationSwitch::default(), || {
                compare_scoped("id", Comparison::Equal, 1, 1)
            });
            assert!(clean);
            assert_eq!(inner.count("id").unwrap().evaluations, 1);
            assert!(!compare_scoped("id", Comparison::Equal, 1, 1));

            let panicked = std::panic::catch_unwind(|| {
                with_mutation_switch(MutationSwitch::default(), || {
                    assert!(compare_scoped("id", Comparison::Equal, 1, 1));
                    panic!("driver panicked");
                });
            });
            assert!(panicked.is_err());
            assert!(!compare_scoped("id", Comparison::Equal, 1, 1));
        });
        assert_eq!(outer.count("id").unwrap().evaluations, 2);
        assert!(compare_scoped("id", Comparison::Equal, 1, 1));
    }
}
