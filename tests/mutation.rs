#[path = "../examples/todo/app.rs"]
mod app;

use std::cmp::Ordering;

use serde_json::Value;
use tenkei::{
    compare,
    mutation::{Comparison, MutationSwitch, SiteCount},
    read_trace,
};

#[test]
fn a_runtime_mutation_changes_the_todo_duplicate_branch() {
    let trace = read_trace(include_str!("../fixtures/todo-lifecycle.itf.json")).unwrap();
    let site = "todo.duplicate.skip";
    let mut reference = app::TodoApp::default();
    let mut instrumented = app::TodoApp::default();
    let mut mutated = app::TodoApp::default();
    let mut clean_switch = MutationSwitch::default();
    let mut active_switch = MutationSwitch::new(Some(site.to_owned()));
    let expected: Vec<_> = trace.iter().map(|step| step.expected.clone()).collect();
    let mut observed = Vec::<Value>::new();
    for step in &trace {
        let command = || serde_json::from_value(step.command.clone()).unwrap();
        let reference = serde_json::to_value(reference.apply(command(), false)).unwrap();
        assert_eq!(reference, step.expected);
        let clean = instrumented.apply_with_duplicate_check(command(), false, |present| {
            clean_switch.choose(site, present, false)
        });
        assert_eq!(serde_json::to_value(clean).unwrap(), reference);

        let changed = mutated.apply_with_duplicate_check(command(), false, |present| {
            active_switch.choose(site, present, false)
        });
        observed.push(serde_json::to_value(changed).unwrap());
    }
    let difference = compare("todo.unique_ids", &expected, &observed).unwrap_err();
    assert_eq!((difference.step, difference.path.as_str()), (3, "/status"));
    assert_eq!(
        clean_switch.count(site),
        Some(SiteCount {
            evaluations: 2,
            infections: 1,
            original_true: 1,
        })
    );
    assert_eq!(active_switch.count(site), clean_switch.count(site));
    assert_eq!(active_switch.count("untouched"), None);
}

#[test]
fn comparison_mutation_only_infects_a_boundary_it_changes() {
    let site = "boundary";
    let mut active = MutationSwitch::new(Some(site.to_owned()));
    assert!(active.compare(site, Comparison::Less, Some(Ordering::Equal)));
    assert!(!active.compare(site, Comparison::Less, None));
    assert!(active.compare(site, Comparison::Less, Some(Ordering::Less)));
    assert_eq!(
        active.count(site),
        Some(SiteCount {
            evaluations: 3,
            infections: 1,
            original_true: 1,
        })
    );
}
