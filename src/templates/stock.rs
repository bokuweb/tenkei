use std::{error::Error, process::ExitCode};

use serde_json::{Value, json};
use tenkei::{Step, conformance, read_trace};

fn create_driver() -> impl FnMut(&Value) -> Result<Value, Box<dyn Error>> {
    let mut remaining = 1;
    move |command| {
        let accepted = match command.as_str() {
            Some("start") => {
                remaining = 1;
                true
            }
            Some("reserve") if remaining > 0 => {
                remaining -= 1;
                true
            }
            Some("reserve") => false,
            _ => return Err(format!("unknown command: {command}").into()),
        };
        Ok(json!({ "remaining": remaining, "accepted": accepted }))
    }
}

fn verify(steps: Vec<Step>) -> Result<(), Box<dyn Error>> {
    let count = steps.len();
    let report = conformance::replay("stock.no_oversell", vec![steps], &[], create_driver)?;
    if let Some(diff) = report.divergences.first() {
        return Err(serde_json::to_string(&diff.mismatch)?.into());
    }
    if !report.passed() {
        return Err(serde_json::to_string(&report)?.into());
    }
    println!("stock.no_oversell passed ({count} observations)");
    Ok(())
}

fn main() -> ExitCode {
    match read_trace(include_str!("../stock.itf.json")) {
        Ok(steps) => match verify(steps) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

#[test]
fn saved_history() -> Result<(), Box<dyn Error>> {
    verify(read_trace(include_str!("../stock.itf.json"))?)
}

#[test]
fn reserve_last_item() -> Result<(), Box<dyn Error>> {
    let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("stock.qnt");
    verify(tenkei::quint::run_test_file(&spec, "stock", "reserveTest")?)
}
