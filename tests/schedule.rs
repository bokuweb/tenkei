use std::convert::Infallible;
use tenkei::schedule::{ControlError, RunError, Scheduler, TieBreak};

#[test]
fn time_cut_defers_future_events_and_preserves_tie_order() {
    let mut scheduler = Scheduler::new(TieBreak::Fifo);
    scheduler.schedule(5, "first").unwrap();
    scheduler.schedule(5, "second").unwrap();
    scheduler.schedule(8, "later").unwrap();

    let mut seen = Vec::new();
    assert_eq!(
        scheduler.run_until(5, 2, |clock, event| {
            seen.push((clock.now(), event));
            Ok::<_, Infallible>(())
        }),
        Ok(2),
    );
    assert_eq!(seen, [(5, "first"), (5, "second")]);
    assert_eq!(
        scheduler.run_until(8, 1, |clock, event| {
            seen.push((clock.now(), event));
            Ok::<_, Infallible>(())
        }),
        Ok(1),
    );
    assert_eq!(seen[2], (8, "later"));
}

#[test]
fn self_scheduled_work_exhausts_a_turn_bound() {
    let mut scheduler = Scheduler::new(TieBreak::Fifo);
    scheduler.schedule(0, ()).unwrap();
    assert_eq!(
        scheduler.run_until(8, 3, |clock, event| clock.schedule(0, event)),
        Err(RunError::Control(ControlError::TurnLimit)),
    );
    assert_eq!(scheduler.now(), 0);
}

#[test]
fn seeded_perturbation_is_reproducible_without_changing_deadlines() {
    fn run(order: TieBreak) -> Vec<(u64, u64)> {
        let mut scheduler = Scheduler::new(order);
        for index in 0..8 {
            scheduler.schedule(index % 2, index).unwrap();
        }
        let mut seen = Vec::new();
        scheduler
            .run_until(1, 8, |clock, index| {
                seen.push((clock.now(), index));
                Ok::<_, Infallible>(())
            })
            .unwrap();
        seen
    }

    let perturbed = run(TieBreak::Seeded(9));
    assert_eq!(perturbed, run(TieBreak::Seeded(9)));
    assert_ne!(perturbed, run(TieBreak::Fifo));
    assert!(perturbed.iter().all(|(at, index)| *at == index % 2));
    assert!(perturbed.windows(2).all(|pair| pair[0].0 <= pair[1].0));
}
