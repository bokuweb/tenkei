use serde_json::json;
use tenkei::registry::{HistoryRoute, Law, Registry, RegistryError};

fn law(id: &str, owns: &[&str]) -> Law {
    Law {
        id: id.into(),
        statement: "A duplicate ID leaves the first Todo unchanged.".into(),
        authority: "specs/todo.qnt#todoLifecycleTest".into(),
        limits: "One Todo list.".into(),
        owns: owns.iter().map(|path| (*path).into()).collect(),
    }
}

#[test]
fn laws_keep_their_proof_metadata_and_can_share_sources() {
    let mut registry = Registry::default();
    let duplicate = law("todo.duplicate", &["examples/todo/app.rs#TodoApp::apply"]);
    let title = law("todo.title", &["examples/todo/app.rs#TodoApp::apply"]);
    registry.register(duplicate.clone()).unwrap();
    registry.register(title.clone()).unwrap();

    assert_eq!(registry.get("todo.duplicate"), Ok(&duplicate));
    assert_eq!(registry.get("todo.title"), Ok(&title));
    assert_eq!(
        registry.get("todo"),
        Err(RegistryError::UnknownId { id: "todo".into() })
    );
    assert_eq!(
        registry.register(duplicate),
        Err(RegistryError::DuplicateId {
            id: "todo.duplicate".into()
        })
    );
}

#[test]
fn registry_rejects_empty_evidence_and_nonlocal_selectors() {
    let mut registry = Registry::default();
    let mut missing = law("todo.unique", &["src/todo.rs"]);
    missing.authority = " ".into();
    assert!(matches!(
        registry.register(missing),
        Err(RegistryError::BlankField {
            field: "authority",
            ..
        })
    ));
    assert!(matches!(
        registry.register(law("todo.unique", &[])),
        Err(RegistryError::EmptyOwnership { .. })
    ));
    for selector in [
        "",
        "/src/todo.rs",
        "../todo.rs",
        "src/../todo.rs",
        "src/./todo.rs",
        "src//todo.rs",
        "src/.. /todo.rs",
        "C:/src/todo.rs",
        "src\\..\\todo.rs",
        "src/*.rs",
        "src/todo.rs#",
        "src/todo.rs#Todo::",
        "src/todo.rs#Todo..apply",
        "src/todo.rs#Todo#apply",
    ] {
        assert!(
            matches!(
                registry.register(law("todo.unique", &[selector])),
                Err(RegistryError::InvalidSelector { .. })
            ),
            "{selector:?}"
        );
    }
    assert_eq!(registry.laws().count(), 0);
}

#[test]
fn manifests_are_stable_and_validate_on_load() {
    let a = law("a", &["src/z.rs", "src/a.rs", "src/z.rs"]);
    let z = law("z", &["src/z.rs"]);
    let first: Registry = serde_json::from_value(json!({ "laws": [z, a] })).unwrap();
    let second: Registry = serde_json::from_value(json!({ "laws": [a, z] })).unwrap();
    let actual = serde_json::to_value(&first).unwrap();
    assert_eq!(actual, serde_json::to_value(second).unwrap());
    assert_eq!(actual["laws"][0]["id"], "a");
    assert_eq!(actual["laws"][0]["owns"], json!(["src/a.rs", "src/z.rs"]));
    assert_eq!(actual["laws"][1]["id"], "z");
    let decoded: Registry = serde_json::from_value(actual).unwrap();
    assert_eq!(decoded, first);

    let bad = law("bad", &["../escape"]);
    assert!(serde_json::from_value::<Registry>(json!({ "laws": [bad] })).is_err());
    assert!(serde_json::from_value::<Registry>(json!({ "laws": [z, z] })).is_err());
}

#[test]
fn only_pinned_production_histories_count_as_reproducible() {
    for route in [
        HistoryRoute::Constructed {
            name: "duplicate".into(),
        },
        HistoryRoute::FixedHistory {
            id: "artifact".into(),
        },
        HistoryRoute::FixedSeed { seed: 123 },
        HistoryRoute::EnumeratedCase { index: 0 },
    ] {
        assert!(route.is_reproducible());
    }

    let random = HistoryRoute::UnpinnedRandom { observed_seed: 123 };
    let calibration = HistoryRoute::Calibration {
        name: "allow duplicate".into(),
    };
    assert!(!random.is_reproducible());
    assert!(!calibration.is_reproducible());
    assert!(!HistoryRoute::FixedHistory { id: " ".into() }.is_reproducible());
    assert_eq!(
        serde_json::to_value(random).unwrap(),
        json!({ "kind": "unpinned_random", "observed_seed": 123 })
    );
}
