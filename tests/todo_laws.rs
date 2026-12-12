#[path = "../examples/todo/app.rs"]
mod app;

use std::error::Error;

use app::TodoApp;
use tenkei::{
    compare,
    evidence::{
        EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence,
    },
    mutation::{MutationSwitch, with_bounded_mutation_switch},
    read_trace,
    registry::HistoryRoute,
};

tenkei::oracle_test! {
    id: "todo.lifecycle",
    statement: "Todo operations return the status and state specified by Quint",
    authority: "specs/todo.qnt",
    limits: "The fixed lifecycle history",
    owns: ["examples/todo/app.rs"],
    fn verifies_todo_lifecycle() -> Result<(), Box<dyn Error>> {
        let steps = read_trace(include_str!("../fixtures/todo-lifecycle.itf.json"))?;
        let mut expected = Vec::with_capacity(steps.len());
        let mut app = TodoApp::default();
        let key = ObservationRoute {
            law: "todo.lifecycle".into(),
            test: "verifies_todo_lifecycle".into(),
            route: HistoryRoute::FixedHistory { id: "todo-lifecycle".into() },
        };
        let (actual, switch) = with_bounded_mutation_switch(MutationSwitch::from_environment()?, &key, || {
            steps
                .into_iter()
                .map(|step| {
                    expected.push(step.expected);
                    serde_json::to_value(app.apply(serde_json::from_value(step.command)?, false))
                })
                .collect::<serde_json::Result<Vec<_>>>()
        })?;
        let actual = actual?;
        switch.evidence(ObservationEvidence::new(key.clone(), &actual)?).append_to_capture()?;
        if let Err(mismatch) = compare(&key.law, &expected, &actual) {
            eprintln!("{}", RoutedLawEvidence {
                test: key.test,
                route: key.route,
                kind: EvidenceKind::Behavior,
                witness: LawEvidence {
                    law: mismatch.law,
                    checkpoint: mismatch.step.to_string(),
                    path: mismatch.path,
                },
            });
            return Err("Todo observation diverged from Quint".into());
        }
        Ok(())
    }
}
