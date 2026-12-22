use super::{Detection, PairedRegression, ReplayPair, ReplaySchedule, tests::trial};
use serde_json::{Value, json};

fn trace() -> Value {
    json!({"maxEvents": 11, "until": 500, "events": [
        {"kind":"start",    "at":0,   "id":0},
        {"kind":"set",      "at":0,   "id":1, "delay":0},
        {"kind":"start",    "at":0,   "id":1},
        {"kind":"interval", "at":0,   "id":2, "delay":1},
        {"kind":"fire",     "at":1,   "id":1},
        {"kind":"fire",     "at":1,   "id":2},
        {"kind":"fire",     "at":2,   "id":2},
        {"kind":"clear",    "at":2,   "id":2},
        {"kind":"complete", "at":2,   "id":1},
        {"kind":"complete", "at":2,   "id":0},
        {"kind":"tick",     "at":500, "id":0}
    ]})
}

fn record(pair: &mut ReplayPair, trace: &Value) {
    for row in [&mut pair.baseline, &mut pair.candidate] {
        row.clock = "vitest".into();
        row.schedule = Some(serde_json::from_value(trace.clone()).unwrap());
    }
}

fn timed(trace: &Value) -> PairedRegression {
    let mut p = trial();
    record(&mut p.before, trace);
    record(&mut p.after, trace);
    p
}

#[test]
fn require_a_schedule_exactly_when_using_a_clock() {
    let mut p = trial();
    for pair in [&mut p.before, &mut p.after] {
        for row in [&mut pair.baseline, &mut pair.candidate] {
            row.clock = "vitest".into();
        }
    }
    assert!(p.classify().is_err());
    let mut p = timed(&trace());
    for pair in [&mut p.before, &mut p.after] {
        for row in [&mut pair.baseline, &mut pair.candidate] {
            row.clock = "none".into();
        }
    }
    assert!(p.classify().is_err());
}

#[test]
fn only_the_release_can_change_the_interleaving_or_completion_order() {
    for (a, b) in [(1, 2), (4, 5), (8, 9)] {
        let mut p = timed(&trace());
        assert_eq!(p.classify(), Ok(Detection::CandidateOnly));
        let mut changed = trace();
        changed["events"].as_array_mut().unwrap().swap(a, b);
        p.after.candidate.schedule = Some(serde_json::from_value(changed.clone()).unwrap());
        assert!(p.classify().is_err());
        record(&mut p.after, &changed);
        assert_eq!(p.classify(), Ok(Detection::CandidateOnly));
    }
}

#[test]
fn both_releases_must_use_the_same_budget() {
    let mut p = timed(&trace());
    let mut changed = trace();
    changed["maxEvents"] = json!(128);
    record(&mut p.after, &changed);
    assert!(p.classify().is_err());
    changed["maxEvents"] = json!(11);
    changed["until"] = json!(501);
    changed["events"][10]["at"] = json!(501);
    record(&mut p.after, &changed);
    assert!(p.classify().is_err());
}

#[test]
fn reject_even_identical_invalid_schedules() {
    for (path, value) in [
        ("/maxEvents", json!(10)),
        ("/events/10/at", json!(499)),
        ("/events/10/id", json!(1)),
        ("/events/7/at", json!(1)),
        ("/events/0/kind", json!("complete")),
        ("/events/2/id", json!(2)),
        ("/events/2/id", json!(0)),
        ("/events/8/id", json!(0)),
        ("/events/3/id", json!(3)),
        ("/events/3/id", json!(1)),
        ("/events/1/delay", json!(2)),
        ("/events/6/at", json!(1)),
        ("/events/5/id", json!(1)),
        ("/events/5/kind", json!("clear")),
        ("/events/7/kind", json!("fire")),
    ] {
        let mut bad = trace();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(timed(&bad).classify().is_err(), "{bad}");
    }
    for index in [4, 7, 8, 10] {
        let mut bad = trace();
        bad["events"].as_array_mut().unwrap().remove(index);
        assert!(timed(&bad).classify().is_err(), "{bad}");
    }
}

#[test]
fn clearing_before_fire_is_valid_but_some_timer_must_fire() {
    let mut changed = trace();
    changed["events"][4]["kind"] = json!("clear");
    assert_eq!(timed(&changed).classify(), Ok(Detection::CandidateOnly));
    changed["events"].as_array_mut().unwrap().drain(5..7);
    assert!(timed(&changed).classify().is_err());
}

#[test]
fn require_integer_times_and_delay_only_on_timer_creation() {
    for index in [1, 3] {
        let mut bad = trace();
        bad["events"][index]
            .as_object_mut()
            .unwrap()
            .remove("delay");
        assert!(timed(&bad).classify().is_err());
    }
    let mut bad = trace();
    bad["events"][4]["delay"] = json!(0);
    assert!(timed(&bad).classify().is_err());
    for (index, field, value) in [
        (4, "delay", Value::Null),
        (1, "delay", json!(-1)),
        (1, "at", json!(0.5)),
        (1, "kind", json!("unknown")),
    ] {
        let mut bad = trace();
        bad["events"][index][field] = value;
        assert!(serde_json::from_value::<ReplaySchedule>(bad).is_err());
    }
}
