use std::{error::Error, process::ExitCode};

use serde_json::json;
use tenkei::{Step, compare, read_trace};

fn verify(steps: Vec<Step>) -> Result<(), Box<dyn Error>> {
    let mut remaining = 1;
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for step in steps {
        let accepted = match step.command.as_str() {
            Some("start") => {
                remaining = 1;
                true
            }
            Some("reserve") if remaining > 0 => {
                remaining -= 1;
                true
            }
            Some("reserve") => false,
            _ => return Err(format!("unknown command: {}", step.command).into()),
        };
        expected.push(step.expected);
        actual.push(json!({ "remaining": remaining, "accepted": accepted }));
    }
    if let Err(diff) = compare("stock.no_oversell", &expected, &actual) {
        return Err(serde_json::to_string(&diff)?.into());
    }
    println!("stock.no_oversell passed ({} observations)", actual.len());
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
fn reserve_last_item() -> Result<(), Box<dyn Error>> {
    let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("stock.qnt");
    verify(tenkei::quint::run_test_file(&spec, "stock", "reserveTest")?)
}
