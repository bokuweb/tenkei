use std::collections::BTreeMap;
use tenkei::probe::{ProbeControl, Probes, ReachMismatch};

#[test]
fn a_reached_probe_can_report_that_a_branch_was_never_entered() {
    let mut telemetry = Probes::new(ProbeControl::Natural);
    telemetry.record("duplicate", false);
    telemetry.record("duplicate", false);

    assert_eq!(telemetry.count("duplicate").unwrap().evaluations, 2);
    assert_eq!(telemetry.count("duplicate").unwrap().entries, 0);
    assert_eq!(
        telemetry.compare(&BTreeMap::from([("duplicate".into(), false)])),
        Ok(())
    );
}

#[test]
fn omitted_probes_and_forced_entries_fail_distinctly() {
    for entered in [false, true] {
        let prediction = BTreeMap::from([("duplicate".into(), entered)]);
        let mut omitted = Probes::new(ProbeControl::Omit("duplicate".into()));
        omitted.record("duplicate", entered);
        assert_eq!(
            omitted.compare(&prediction),
            Err(ReachMismatch::Missing {
                name: "duplicate".into(),
                expected: entered
            }),
        );

        let mut forced = Probes::new(ProbeControl::Force {
            name: "duplicate".into(),
            entered: !entered,
        });
        forced.record("duplicate", entered);
        assert_eq!(
            forced.compare(&prediction),
            Err(ReachMismatch::WrongEntry {
                name: "duplicate".into(),
                expected: entered,
                observed: !entered,
            }),
        );
    }
}

#[test]
fn work_bounds_compare_site_counts_without_rounding() {
    use tenkei::probe::{WorkBound, WorkViolation};

    assert_eq!(WorkBound::from_hundredths(99), None);
    let bound = WorkBound::from_hundredths(120).unwrap();
    assert_eq!(bound.check(10, 12), Ok(()));
    assert_eq!(
        bound.check(10, 13),
        Err(WorkViolation {
            ratio_hundredths: 120,
            baseline: 10,
            observed: 13,
        }),
    );
    assert!(bound.check(0, 1).is_err());
    assert!(bound.check(u64::MAX, u64::MAX).is_ok());
}
