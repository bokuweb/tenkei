use std::{
    env,
    error::Error,
    fs,
    io::{self, Read},
    process::ExitCode,
};

use tenkei::{compare_json, read_trace};

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [command, path] if command == "trace" => {
            let steps = read_trace(&fs::read_to_string(path)?)?;
            println!("{}", serde_json::to_string(&steps)?);
            Ok(ExitCode::SUCCESS)
        }
        [command] if command == "compare" => {
            let mut source = String::new();
            io::stdin().lock().read_to_string(&mut source)?;
            if let Some(mismatch) = compare_json(&source)? {
                eprintln!("{}", serde_json::to_string(&mismatch)?);
                return Ok(ExitCode::from(1));
            }
            Ok(ExitCode::SUCCESS)
        }
        _ => Err("usage: tenkei trace <trace.itf.json> | tenkei compare".into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
