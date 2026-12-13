use serde_json::{Value, json};
use tenkei::{
    compare, compare_json,
    evidence::{EvidenceKind, LawEvidence, RoutedLawEvidence},
    read_trace,
    registry::HistoryRoute,
};

fn trace(states: Value) -> String {
    json!({"#meta": {"format": "ITF", "status": "ok"}, "states": states}).to_string()
}

#[test]
fn projects_only_commands_and_observations() {
    let source = trace(json!([
        {
            "command": {"tag": "Start", "value": {"#tup": []}},
            "observation": {"position": {"#tup": [{"#bigint": "-5"}, {"#bigint": "9007199254740991"}]}},
            "internal": {"#set": []}
        }
    ]));
    let steps = read_trace(&source).unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].command, json!({"tag": "Start", "value": []}));
    assert_eq!(
        steps[0].expected,
        json!({"position": [-5, 9_007_199_254_740_991i64]})
    );
}

tenkei::oracle_test! {
    id: "itf.valid_projection",
    statement: "Reject unsupported or unsafe JSON representations in a projected Quint command or observation.",
    authority: "README.md#comparison-rules",
    limits: "Only projected command and observation values in successful ITF traces are inspected.",
    owns: ["src/itf.rs"],
    fn rejects_invalid_projections_with_step_context() {
        for observation in [
            json!({"#bigint": "9007199254740992"}),
            json!({"#bigint": "-0"}),
            json!(9_007_199_254_740_992_i64),
            json!(0.75),
            json!({"#tup": {}}),
            json!({"#set": []}),
            json!({"#map": []}),
        ] {
            let source = trace(json!([{"command": "start", "observation": observation}]));
            let error = match read_trace(&source) {
                Err(error) => error.to_string(),
                Ok(_) => {
                    let witness = LawEvidence {
                        law: "itf.valid_projection".into(),
                        checkpoint: "decode observation".into(),
                        path: "/states/0/observation".into(),
                    };
                    let routed = RoutedLawEvidence {
                        test: "rejects_invalid_projections_with_step_context".into(),
                        route: HistoryRoute::Constructed {
                            name: "invalid ITF projections".into(),
                        },
                        kind: EvidenceKind::Behavior,
                        witness: witness.clone(),
                    };
                    panic!("\n{witness}\n{routed}");
                }
            };
            assert!(error.contains("step 0 observation"), "{error}");
        }

        let failed = r##"{"#meta":{"format":"ITF","status":"violation"},"states":[{"command":1,"observation":2}]}"##;
        assert!(read_trace(failed).is_err());
        assert!(read_trace(&trace(json!([]))).is_err());
    }
}

#[test]
fn reports_a_nested_path_and_keeps_missing_distinct_from_null() {
    let values = [
        json!({"same": "state"}),
        json!({"todos": [{"title": "Laundry", "/~": null}]}),
    ];
    let actual = [
        json!({"same": "state"}),
        json!({"todos": [{"title": "Laundry"}]}),
    ];

    let mismatch = compare("todo.lifecycle", &values, &actual).unwrap_err();
    assert_eq!(
        serde_json::to_value(mismatch).unwrap(),
        json!({"law": "todo.lifecycle", "step": 1, "path": "/todos/0/~1~0", "expected": null})
    );
}

#[test]
fn reports_the_first_missing_observation() {
    let expected = [json!(null), json!({"ok": true})];
    let mismatch = compare("todo.lifecycle", &expected, &expected[..1]).unwrap_err();
    assert_eq!(
        serde_json::to_value(mismatch).unwrap(),
        json!({"law": "todo.lifecycle", "step": 1, "path": "", "expected": {"ok": true}})
    );
}

#[test]
fn compares_objects_by_key_and_lists_by_position() {
    let left: Value = serde_json::from_str(r#"{"a":[1,2],"z":true}"#).unwrap();
    let right: Value = serde_json::from_str(r#"{"z":true,"a":[1,2]}"#).unwrap();
    assert!(compare("reordered keys", std::slice::from_ref(&left), &[right]).is_ok());

    let changed = json!({"a": [2, 1], "z": false});
    let mismatch = compare("list order", &[left], &[changed]).unwrap_err();
    assert_eq!(mismatch.path, "/a/0");
    assert_eq!(mismatch.expected, Some(json!(1)));
    assert_eq!(mismatch.actual, Some(json!(2)));
}

#[test]
fn compare_json_keeps_invalid_input_separate_from_mismatches() {
    let empty_law = r#"{"law":" ","expected":[null],"actual":[null]}"#;
    assert!(compare_json(empty_law).is_err());
    let empty_trace = r#"{"law":"state","expected":[],"actual":[]}"#;
    assert!(compare_json(empty_trace).is_err());
    let same = r#"{"law":"state","expected":[null],"actual":[null]}"#;
    assert_eq!(compare_json(same).unwrap(), None);
    let missing = r#"{"law":"state","expected":[null],"actual":[]}"#;
    let mismatch = compare_json(missing).unwrap().unwrap();
    assert_eq!(mismatch.expected, Some(Value::Null));
    assert_eq!(mismatch.actual, None);
}
