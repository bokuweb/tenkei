mod anneal;
mod authored;
mod cargo_runtime;
mod collect;
mod daemon;
mod driver;
mod expanded;
mod gap;
mod init;
mod instrument;
mod kani;
mod lint;
mod machine;
mod node_inputs;
mod proof_features;
mod quint_cli;
mod replay_cli;
mod runtime_gap;

use std::{env, error::Error, fs, io, path::Path, process::ExitCode};

use tenkei::{compare_json, read_trace};

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [command] if command == "--version" || command == "-V" => {
            println!("tenkei {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        [command] if command == "--help" || command == "-h" => {
            println!("{}
{}
{}
{}
{}
tenkei trace <trace.itf.json>
{}
{}
tenkei collect <new-dir> (--lib | --test NAME) [--exact TEST] [--coverage] [--io]
tenkei compare < observations.json
tenkei verify | replay | lint | gap | authored-gap | runtime-gap | cargo-runtime-gap | instrument | node-inputs | daemon", init::USAGE, driver::USAGE, driver::CONFORM_USAGE, machine::USAGE, kani::USAGE, anneal::USAGE, expanded::USAGE);
            Ok(ExitCode::SUCCESS)
        }
        [command, args @ ..] if command == "init" => {
            init::run(args)?;
            Ok(ExitCode::SUCCESS)
        }
        [command, args @ ..] if command == "conform" => driver::conform(args),
        [command, args @ ..] if command == "check" => driver::run(args),
        [command, args @ ..] if command == "io" => {
            machine::execute(args)?;
            Ok(ExitCode::SUCCESS)
        }
        [command, args @ ..] if command == "collect" => {
            collect::run(args)?;
            Ok(ExitCode::SUCCESS)
        }
        [command, args @ ..] if command == "kani" => kani::verify(args),
        [command, args @ ..] if command == "prove" => anneal::prove(args, io::stdout()),
        [command, args @ ..] if command == "prove-expanded" => expanded::prove(args),
        [command, path] if command == "trace" => {
            let steps = read_trace(&driver::read_json_source(fs::File::open(path)?)?)?;
            println!("{}", serde_json::to_string(&steps)?);
            Ok(ExitCode::SUCCESS)
        }
        [command] if command == "compare" => {
            let source = driver::read_json_source(io::stdin().lock())?;
            if let Some(mismatch) = compare_json(&source)? {
                eprintln!("{}", serde_json::to_string(&mismatch)?);
                return Ok(ExitCode::from(1));
            }
            Ok(ExitCode::SUCCESS)
        }
        [command, args @ ..] if command == "gap" => {
            Ok(ExitCode::from(gap::run(args)? as u8))
        }
        [command, args @ ..] if command == "authored-gap" => {
            Ok(ExitCode::from(authored::run(args)? as u8))
        }
        [command, args @ ..] if command == "daemon" => {
            Ok(ExitCode::from(daemon::run(args)? as u8))
        }
        [command, args @ ..] if command == "instrument" => {
            Ok(ExitCode::from(instrument::run(args)?))
        }
        [command, args @ ..] if command == "cargo-runtime-gap" => {
            Ok(ExitCode::from(cargo_runtime::run(args)?))
        }
        [command, args @ ..] if command == "runtime-gap" => {
            Ok(ExitCode::from(runtime_gap::run(args)?))
        }
        [command, path] if command == "node-inputs" => {
            Ok(ExitCode::from(node_inputs::check(Path::new(path)).print()?))
        }
        [command, args @ ..] if command == "verify" => quint_cli::run(args),
        [command, args @ ..] if command == "replay" => {
            Ok(ExitCode::from(replay_cli::run(args)?))
        }
        [command, args @ ..] if command == "lint" => {
            Ok(ExitCode::from(lint::run(args)? as u8))
        }
        _ => Err(format!("usage: {0} | tenkei init <new-directory> [--path <tenkei-crate>] | tenkei trace <trace.itf.json> | tenkei compare | tenkei replay --artifact <file> --test <adapter id> [--history original|reduced] [--timeout-ms <milliseconds>] -- <test command> | tenkei gap --output <directory> [--gaps-of <previous output>] [--only <id|key|name>] [--diff-base <rev>] [--sample <count> [--sample-seed <n>]] [--seed <n>] [--env-prefix <prefix>] [--build-timeout-ms <milliseconds>] [--test-timeout-ms <milliseconds>] [--package <name>] [--features <features>] [--all-features] [--no-default-features] (--file <source.rs> | --discover-laws [--law <id>] [--law-file <workspace-relative source>] [--test-name <exact libtest name>] [--require-reproducible] | --manifest <file> (--law <id> | --law-tests <file>) [--require-reproducible]) | tenkei authored-gap --manifest <file> [--observe] (--mutation <file> | (--patch <file> | --catalog <dir>) --law <id>) [--require-reproducible] --output <directory> -- <test command> | tenkei instrument --list <input.rs> | tenkei instrument --file <input.rs> (--plan <plan.json> | --line <line> --column <byte column> --site <id>) --output <fresh.rs> | tenkei cargo-runtime-gap --package <name> (--discover-laws [--law <id>] | (--bin <name>|--example <name>) (--list|--source <file>|--plan <file>)) --output <directory> [-- <adapter args>] | tenkei runtime-gap --site <site> [--site <site>] --output <fresh directory> [--timeout-ms <milliseconds>] [--node-inputs <preload.ts>] [--node-cache <dir>] [--audit-reuse | --audit-sample <percent> [--audit-seed <u64>]] -- <test command> | tenkei node-inputs <journal.ndjson> | tenkei lint [--oracle <file>] [--model <file#function>] [--production <file>] | tenkei daemon <serve|status|stop> --socket <path> | tenkei daemon check --socket <path> [--watch] -- <gap options> | {1}", driver::USAGE, quint_cli::USAGE).into()),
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
