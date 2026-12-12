mod calls;
mod equivalence;
mod modules;
mod scalar;
mod selection;

use std::{
    error::Error,
    fs, io,
    path::Path,
    process::{Command, ExitCode},
    time::Duration,
};

use quote::ToTokens;
use serde_json::{Value, json};
use syn::{Item, spanned::Spanned};
use tenkei::process::{Completion, run};

use crate::{anneal, proof_features::Features};
use scalar::Observation;

type Failure = Box<dyn Error>;
const TOOLCHAIN: &str = "nightly-2026-08-21";
const TARGET: &str = "x86_64-unknown-linux-gnu";
pub const USAGE: &str = "tenkei prove-expanded --manifest-path Cargo.toml --proof-dir DIR --function PATH[::<ARGS>] [--inline-scalar [--changed INDEX.FIELD | --delta INDEX.FIELD=AMOUNT [--nonzero]]] [--no-default-features] [--features NAMES]";

fn compile(command: &mut Command) -> Result<(), Failure> {
    match run(command, Some(Duration::from_secs(600)))? {
        Completion::Exited(status) if status.success() => Ok(()),
        Completion::Exited(status) => Err(format!("Rust compilation failed ({status})").into()),
        Completion::TimedOut => Err("Rust compilation timed out".into()),
    }
}

fn extract<'a>(
    source: &'a str,
    file: &syn::File,
    path: &str,
    generic: bool,
) -> Result<&'a str, Failure> {
    let mut items = &file.items;
    let mut parts = path.split("::").peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            for item in items {
                if let Item::Fn(f) = item
                    && f.sig.ident == part
                {
                    if f.sig.asyncness.is_some() || f.sig.abi.is_some() {
                        return Err("expected a synchronous Rust function".into());
                    }
                    let needs_arguments = !f.sig.generics.params.is_empty();
                    if needs_arguments != generic {
                        return Err(
                            "expected matching generic arguments for the entry point".into()
                        );
                    }
                    let start = f.span().byte_range().start;
                    let end = f.block.brace_token.span.close().byte_range().end;
                    return source
                        .get(start..end)
                        .ok_or("invalid expanded source span".into());
                }
            }
            break;
        }
        items = items
            .iter()
            .find_map(|item| match item {
                Item::Mod(module) if module.ident == part => {
                    module.content.as_ref().map(|(_, items)| items)
                }
                _ => None,
            })
            .ok_or("module missing from the expanded crate")?;
    }
    Err("function missing from the expanded crate".into())
}

fn body<'a>(mir: &'a str, name: &str) -> Result<&'a str, Failure> {
    let prefix = format!("fn {name}(");
    let mut matches = mir
        .match_indices(&prefix)
        .filter(|(i, _)| *i == 0 || mir.as_bytes()[i - 1] == b'\n');
    let (start, _) = matches.next().ok_or("function missing from compiler MIR")?;
    if matches.next().is_some() {
        return Err("ambiguous function in compiler MIR".into());
    }
    let end = mir[start..]
        .find("\n}\n")
        .ok_or("incomplete compiler MIR")?;
    Ok(&mir[start..start + end + 2])
}

fn entry_path(function: &str) -> &str {
    function
        .split_once("::<")
        .map_or(function, |(path, _)| path)
}

fn entry_arguments(function: &str, inline: bool) -> Result<Option<syn::PathArguments>, Failure> {
    let path = entry_path(function);
    if path
        .split("::")
        .any(|s| !syn::parse_str::<syn::Ident>(s).is_ok_and(|ident| ident == s))
    {
        return Err(USAGE.into());
    }
    let suffix = &function[path.len()..];
    if suffix.is_empty() {
        return Ok(None);
    }
    if !inline || !suffix.ends_with('>') || suffix.contains("//") {
        return Err("expected concrete generic arguments with --inline-scalar".into());
    }
    let args = syn::parse_str::<syn::AngleBracketedGenericArguments>(suffix)?;
    if args.args.is_empty() {
        return Err("empty generic arguments".into());
    }
    Ok(Some(syn::PathArguments::AngleBracketed(args)))
}

fn subject_name<'a>(function: &'a str, definition: &'a str, inline: bool) -> &'a str {
    let path = if inline {
        entry_path(function)
    } else {
        definition
    };
    path.rsplit("::").next().unwrap()
}

fn prepare(
    root: &Path,
    manifest: &Path,
    features: &Features,
    function: &str,
    inline: bool,
    observation: Observation,
) -> Result<(Value, scalar::Inputs), Failure> {
    let supplied = entry_arguments(function, inline)?;
    let cargo = || {
        let mut command = Command::new("rustup");
        command
            .args([
                "run",
                TOOLCHAIN,
                "cargo",
                "rustc",
                "--locked",
                "--offline",
                "--release",
                "--lib",
                "--target",
                TARGET,
                "--manifest-path",
            ])
            .arg(manifest)
            .arg("--target-dir")
            .arg(root.join("target"));
        features.apply(&mut command);
        command
    };
    let expanded = root.join("expanded.rs");
    let original = root.join("cargo.mir");
    compile(
        cargo()
            .args(["--", "-Zunpretty=expanded", "-o"])
            .arg(&expanded),
    )?;
    let mut compiler = cargo();
    if supplied.is_some() {
        compiler
            .arg("--message-format=json-render-diagnostics")
            .stdout(fs::File::create(root.join("selection.jsonl"))?);
    }
    compile(
        compiler
            .args(["--", "-Ztrim-diagnostic-paths=no"])
            .arg(format!("--emit=mir={}", original.display())),
    )?;
    let file = fs::read_to_string(expanded)?;
    let syntax = syn::parse_file(&file)?;
    let definition = match modules::Scope::function(&syntax.items, entry_path(function)) {
        Some(path) => path,
        None if !inline => function.to_owned(),
        None => return Err("missing or ambiguous public function in the expanded crate".into()),
    };
    let expanded_source = extract(&file, &syntax, &definition, supplied.is_some())?;
    let name = subject_name(function, &definition, inline);
    let mir = fs::read_to_string(original)?;
    let expected = body(&mir, &definition)?;
    let selection = supplied
        .map(|_| selection::resolve(root, manifest, function, &definition))
        .transpose()?;
    let entry = selection
        .as_ref()
        .map(|selected| {
            calls::Callee::free(
                &syntax.items,
                &definition,
                expected,
                modules::CallSite::Selected,
                &selected.arguments,
            )
            .ok_or("unsupported compiler-selected entry arguments")
        })
        .transpose()?;
    let mut callees = std::collections::BTreeMap::new();
    let (source, mut inputs) = if inline {
        let libraries = calls::Libraries::collect(
            cargo(),
            root,
            manifest,
            &definition,
            expected,
            syntax.items,
        )?;
        scalar::project(
            entry.as_ref().map_or(expected, calls::Callee::decision),
            name,
            &libraries,
            &mut callees,
            observation,
        )?
    } else {
        (expanded_source.to_owned(), scalar::Inputs::default())
    };
    let isolated = root.join("isolated.mir");
    let dir = root.join("subject");
    fs::create_dir_all(dir.join("src"))?;
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"subject\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    let lib = dir.join("src/lib.rs");
    fs::write(&lib, &source)?;
    compile(
        Command::new("rustup")
            .args([
                "run",
                TOOLCHAIN,
                "rustc",
                "--target",
                TARGET,
                "--edition=2021",
                "--crate-type=lib",
                "-O",
                "-Ztrim-diagnostic-paths=no",
                "--emit=mir",
                "-o",
            ])
            .arg(&isolated)
            .arg(lib),
    )?;
    let isolated_mir = fs::read_to_string(isolated)?;
    let actual = body(&isolated_mir, name)?;
    if inline {
        if scalar::lower(actual, name).as_ref() != Some(&source) {
            return Err("isolated scalar expression differs from Cargo MIR".into());
        }
    } else if expected.split_once('(').map(|(_, rest)| rest)
        != actual.split_once('(').map(|(_, rest)| rest)
    {
        return Err("expanded function differs from Cargo MIR".into());
    }
    let mut report = json!({
        "kind": "expanded_function", "function": function, "toolchain": TOOLCHAIN, "target": TARGET,
        "features": features.names, "no_default_features": features.no_defaults,
        "source": source, "mir": expected
    });
    if let Some(selected) = selection {
        inputs.selected = Some(format!(
            "{}{}",
            entry_path(function),
            selected.arguments.to_token_stream()
        ));
        report["selected_item"] = selected.item.into();
    }
    if let Some(entry) = entry {
        report["specialized_mir"] = entry.decision().into();
    }
    if definition != function {
        report["definition"] = definition.into();
    }
    if inline {
        match observation {
            Observation::Return => {}
            Observation::Changed(field) => report["changed"] = field.into(),
            Observation::Delta {
                field,
                amount,
                nonzero,
            } => {
                report["delta"] = format!("{field}={amount}").into();
                if nonzero {
                    report["nonzero"] = true.into();
                }
            }
        }
        report["inline_scalar"] = true.into();
        let mut originals = serde_json::Map::new();
        let mut specializations = serde_json::Map::new();
        for (name, callee) in callees {
            if let Some(specialized) = callee.specialized {
                specializations.insert(name.clone(), specialized.into());
            }
            originals.insert(name, callee.mir.into());
        }
        report["callees"] = originals.into();
        if !specializations.is_empty() {
            report["specializations"] = specializations.into();
        }
        report["expanded_source"] = expanded_source.into();
        report["isolated_mir"] = actual.into();
    }
    Ok((report, inputs))
}

pub fn prove(args: &[String]) -> Result<ExitCode, Failure> {
    let [manifest, file, proof, dir, flag, function, flags @ ..] = args else {
        return Err(USAGE.into());
    };
    if manifest != "--manifest-path" || proof != "--proof-dir" || flag != "--function" {
        return Err(USAGE.into());
    }
    let mut features = Features::default();
    let mut inline = false;
    let mut changed = None;
    let mut delta = None;
    let mut nonzero = false;
    let mut iter = flags.iter();
    while let Some(flag) = iter.next() {
        if flag == "--inline-scalar" && !inline {
            inline = true;
        } else if flag == "--changed" && changed.is_none() {
            changed = Some(iter.next().ok_or(USAGE)?.as_str());
        } else if flag == "--delta" && delta.is_none() {
            delta = Some(iter.next().ok_or(USAGE)?.as_str());
        } else if flag == "--nonzero" && !nonzero {
            nonzero = true;
        } else if !features.consume(flag, &mut iter)? {
            return Err(USAGE.into());
        }
    }
    let observation = match (changed, delta, nonzero) {
        (None, None, false) => Observation::Return,
        (Some(field), None, false) if inline => Observation::Changed(field),
        (None, Some(spec), _) if inline => {
            let (field, value) = spec.split_once('=').ok_or(USAGE)?;
            let amount = value.parse::<i128>().map_err(|_| USAGE)?;
            if amount.to_string() != value {
                return Err(USAGE.into());
            }
            Observation::Delta {
                field,
                amount,
                nonzero,
            }
        }
        _ => return Err(USAGE.into()),
    };
    let root = tempfile::tempdir()?;
    let original = fs::canonicalize(file)?;
    let (mut report, inputs) = prepare(
        root.path(),
        &original,
        &features,
        function,
        inline,
        observation,
    )?;
    if inline {
        let check = equivalence::check(root.path(), &original, &features, function, &inputs)?;
        let passed = check["status"] == "verified";
        report["equivalence"] = check;
        if !passed {
            serde_json::to_writer(io::stdout(), &report)?;
            return Ok(ExitCode::FAILURE);
        }
    }
    let definition = report["definition"].as_str().unwrap_or(function);
    let mut receipt = Vec::new();
    let code = anneal::prove(
        &[
            manifest.clone(),
            root.path().join("subject/Cargo.toml").display().to_string(),
            proof.clone(),
            dir.clone(),
            "--select".into(),
            subject_name(function, definition, inline).into(),
        ],
        &mut receipt,
    )?;
    report["receipt"] = serde_json::from_slice(&receipt)?;
    serde_json::to_writer(io::stdout(), &report)?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_entry_selects_the_public_name_and_concrete_arguments() {
        let function = "api::check::<catalog::Batch<bool, 3>, false>";
        let definition = "inner::decide";
        assert_eq!(entry_path(function), "api::check");
        assert_eq!(subject_name(function, definition, true), "check");
        assert!(entry_arguments(function, true).unwrap().is_some());
        assert!(entry_arguments(function, false).is_err());
        for invalid in [
            "api::check::<>",
            "check::<bool>::other",
            "check::<{1+}>",
            "check::<bool>//",
            "check::<bool",
        ] {
            assert!(entry_arguments(invalid, true).is_err(), "{invalid}");
        }
    }

    #[test]
    fn generic_entry_substitutes_local_types_and_typed_constants() {
        let file = syn::parse_file(
            "
            pub mod catalog { pub struct Batch<T, const N: usize> { pub item: T } }
            pub fn decide<T, const LIMIT: u8>(_: &T, _: u8) -> bool { true }
        ",
        )
        .unwrap();
        let mir = "fn decide(_1: &T, _2: u8) -> bool { _0 = Lt(copy _2, const LIMIT); }";
        let bind = |function| {
            let args = entry_arguments(function, true).unwrap().unwrap();
            calls::Callee::free(
                &file.items,
                "decide",
                mir,
                modules::CallSite::Function,
                &args,
            )
        };
        let selected = bind("decide::<catalog::Batch<bool, 3>, 7>").unwrap();
        assert_eq!(selected.mir, mir);
        assert_eq!(
            selected.decision(),
            "fn decide(_1: &catalog::Batch<bool, 3>, _2: u8) -> bool { _0 = Lt(copy _2, const 7_u8); }"
        );
        assert!(bind("decide::<bool>").is_none());
        assert!(bind("decide::<bool, false>").is_none());
        assert!(bind("decide::<bool, 1, 2>").is_none());
    }

    #[test]
    #[ignore = "requires pinned nightly, x86_64 Linux std and cargo-kani"]
    fn rustc_checks_entry_bounds_and_constant_expressions() -> Result<(), Failure> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let manifest = dir.join("stock/Cargo.toml");
        fs::create_dir_all(dir.join("stock/src"))?;
        fs::write(
            &manifest,
            "[package]\nname = \"stock\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
        )?;
        fs::write(
            dir.join("stock/src/lib.rs"),
            "
            pub const fn floor() -> i32 { -5 }
            pub fn permits<T, const LIMIT: i32>(_: T, count: i32) -> bool
            where for<'a> &'a T: std::ops::Not<Output = bool>, T: Copy {
                count > LIMIT
            }
        ",
        )?;
        compile(
            Command::new("cargo")
                .args(["generate-lockfile", "--offline", "--manifest-path"])
                .arg(&manifest),
        )?;
        let features = Features::default();
        let function = "permits::<bool, { floor() + 1 }>";
        let (report, inputs) = prepare(
            dir,
            &manifest,
            &features,
            function,
            true,
            Observation::Return,
        )?;
        assert_eq!(report["selected_item"], "stock::permits::<bool, -4>");
        assert!(
            report["specialized_mir"]
                .as_str()
                .unwrap()
                .contains("const -4_i32")
        );
        let check = equivalence::check(dir, &manifest, &features, function, &inputs)?;
        assert_eq!(check["status"], "verified");
        Ok(())
    }

    #[test]
    #[ignore = "requires pinned nightly, x86_64 Linux std and cargo-kani"]
    fn checkout_matches_recompiled_scalar_rules() -> Result<(), Failure> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        for name in ["adapter", "policy", "generated", "checkout"] {
            let src = Path::new("examples/reservation").join(name);
            let dest = dir.join(name);
            fs::create_dir_all(dest.join("src"))?;
            for file in ["Cargo.toml", "src/lib.rs"] {
                fs::copy(src.join(file), dest.join(file))?;
            }
        }
        let warehouse = dir.join("checkout/src/warehouse.rs");
        fs::copy("examples/reservation/checkout/src/warehouse.rs", &warehouse)?;
        let adapter = dir.join("adapter/src/lib.rs");
        fs::write(
            &adapter,
            format!("#[inline(never)]\n{}", fs::read_to_string(&adapter)?),
        )?;
        let generated = dir.join("generated/src/lib.rs");
        fs::write(
            &generated,
            fs::read_to_string(&generated)?.replace(
                "pub fn reserve_online",
                "#[inline(never)] pub fn reserve_online",
            ),
        )?;
        let manifest = dir.join("checkout/Cargo.toml");
        compile(
            Command::new("cargo")
                .args(["generate-lockfile", "--offline", "--manifest-path"])
                .arg(&manifest),
        )?;
        let features = Features::default();
        let proofs = dir.join("proofs");
        fs::create_dir(&proofs)?;
        let mut bindings = std::collections::BTreeMap::new();
        for function in [
            "accept",
            "reserve_online",
            "dispatch",
            "policy",
            "order",
            "inventory",
            "gate",
            "all_rules",
            "recursive",
            "twice",
            "after",
            "observe",
            "optional",
            "checked",
            "via_option",
            "via_result",
            "via_record",
            "via_count",
            "cart_owned",
            "cart_route",
            "cart_shared",
            "cart_update",
            "stock_option",
            "stock_result",
            "stock_code",
            "warehouse::prelude::accept::<bool, false>",
            "warehouse::orders::preview",
            "warehouse::orders::claim",
        ] {
            let path = proofs.join(entry_path(function));
            fs::create_dir(&path)?;
            let (report, inputs) = prepare(
                &path,
                &manifest,
                &features,
                function,
                true,
                Observation::Return,
            )?;
            let calls: Vec<_> = report["callees"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            let expected: &[&str] = match function {
                "warehouse::prelude::accept::<bool, false>" => &[
                    "checkout::<bool as warehouse::inventory::FlagValue>::enabled",
                    "checkout::warehouse::inventory::matches::<bool, false>",
                    "checkout::warehouse::inventory::matches::<bool, true>",
                ],
                "warehouse::orders::preview" => &[
                    "checkout::<bool as warehouse::inventory::FlagValue>::enabled",
                    "checkout::<warehouse::orders::Cart as warehouse::orders::Book>::eligible",
                    "checkout::warehouse::inventory::Stock::<bool>::can_take::<bool>",
                    "checkout::warehouse::inventory::matches::<bool, false>",
                    "checkout::warehouse::inventory::matches::<bool, true>",
                ],
                "warehouse::orders::claim" => &[
                    "checkout::<bool as warehouse::inventory::FlagValue>::enabled",
                    "checkout::<warehouse::orders::Cart as warehouse::orders::Book>::eligible",
                    "checkout::warehouse::inventory::Stock::<bool>::can_take::<bool>",
                    "checkout::warehouse::inventory::matches::<bool, false>",
                    "checkout::warehouse::inventory::matches::<bool, true>",
                    "checkout::warehouse::rules::<impl warehouse::orders::Cart>::take",
                ],
                "all_rules" => &["checkout::passes"],
                "recursive" => &["checkout::passes", "checkout::visit"],
                "via_option" => &["checkout::available", "checkout::lookup"],
                "via_result" => &["checkout::approve", "checkout::lookup"],
                "via_record" => &["checkout::accept_stock", "checkout::load_stock"],
                "via_count" => &["checkout::reservation_count"],
                "optional" => &["checkout::<Warehouse as StockCheck>::permit"],
                "checked" => &["checkout::<Warehouse as StockCheck>::check"],
                "cart_route" => &[
                    "checkout::<Cart as Book>::pending",
                    "checkout::Cart::decide",
                    "checkout::Cart::reject",
                ],
                "cart_shared" => &["checkout::<Cart as Book>::pending"],
                "twice" | "observe" | "cart_update" => &["checkout::<Cart as Book>::take"],
                "after" => &[
                    "checkout::<Cart as Book>::pending",
                    "checkout::<Cart as Book>::take",
                ],
                "order" => &["checkout::<Order as Decision>::allowed"],
                "inventory" => &["checkout::<Inventory as Policy>::accept"],
                "gate" => &["checkout::<Gate as Policy>::accept"],
                "policy" => &[
                    "checkout::<Available as Policy>::accept",
                    "checkout::<Reject as Policy>::accept",
                ],
                "dispatch" => &["checkout::check_stock", "checkout::deny"],
                "reserve_online" => &["adapter::available", "generated::reserve_online"],
                _ => &[],
            };
            assert_eq!(calls, expected);
            if function.starts_with("warehouse::") {
                for value in ["false", "true"] {
                    let key = format!("checkout::warehouse::inventory::matches::<bool, {value}>");
                    assert!(
                        report["callees"][&key]
                            .as_str()
                            .unwrap()
                            .contains("const EXPECTED")
                    );
                    assert!(
                        report["specializations"][&key]
                            .as_str()
                            .unwrap()
                            .contains(&format!("const {value})"))
                    );
                }
            }
            eprintln!("{} {}", report["source"], report["callees"]);
            let check = equivalence::check(&path, &manifest, &features, function, &inputs)?;
            let harness = check["harness"].as_str().unwrap();
            if function.starts_with("cart_") {
                assert!(harness.contains(
                    "original::Cart { stock: original::Stock { ready: arg0 }, duplicate: arg1 }"
                ));
            }
            if function == "warehouse::orders::claim" {
                assert!(harness.contains(
                    "original::warehouse::orders::Cart { allocation: original::warehouse::prelude::Allocation { available: arg0 }, duplicate: arg1 }"
                ));
            }
            if function == "stock_code" {
                assert!(harness.contains("if arg1 { Err(arg2) } else { Ok(arg0) }"));
            }
            bindings.insert(function, inputs);
            assert_eq!(check["status"], "verified");
        }
        for (name, observation) in [
            ("quantity", Observation::Changed("0.units")),
            (
                "exact",
                Observation::Delta {
                    field: "0.units",
                    amount: -1,
                    nonzero: true,
                },
            ),
            (
                "typed",
                Observation::Delta {
                    field: "0.units",
                    amount: -1,
                    nonzero: false,
                },
            ),
        ] {
            let path = proofs.join(name);
            fs::create_dir(&path)?;
            let (report, inputs) = prepare(&path, &manifest, &features, "ship", true, observation)?;
            let check = equivalence::check(&path, &manifest, &features, "ship", &inputs)?;
            assert_eq!(check["status"], "verified");
            if name == "exact" {
                assert_eq!(report["delta"], "0.units=-1");
                assert_eq!(report["nonzero"], true);
                assert!(
                    check["harness"]
                        .as_str()
                        .unwrap()
                        .contains("subject::ship(arg0 != 0, arg1)")
                );
            }
            bindings.insert(name, inputs);
        }
        for (function, field) in [
            ("cart_update", "0.stock.ready"),
            ("cart_update", "0.duplicate"),
            ("transfer", "0.ready"),
            ("transfer", "1.ready"),
            ("warehouse::prelude::reserve", "0.allocation.available"),
        ] {
            let path = proofs.join(field);
            fs::create_dir(&path)?;
            let (report, inputs) = prepare(
                &path,
                &manifest,
                &features,
                function,
                true,
                Observation::Changed(field),
            )?;
            assert_eq!(report["changed"], field);
            if function == "warehouse::prelude::reserve" {
                assert_eq!(report["definition"], "warehouse::orders::claim");
                assert_eq!(report["function"], function);
                assert!(
                    report["source"]
                        .as_str()
                        .unwrap()
                        .starts_with("pub fn reserve(")
                );
            }
            if function == "transfer" {
                for name in [
                    "<Stock as Relocate>::relocate",
                    "move_stock",
                    "can_transfer",
                ] {
                    assert!(report["callees"][format!("checkout::{name}")].is_string());
                }
            }
            let check = equivalence::check(&path, &manifest, &features, function, &inputs)?;
            assert_eq!(check["status"], "verified");
            bindings.insert(field, inputs);
        }
        fs::write(
            &adapter,
            fs::read_to_string(&adapter)?.replace("total > reserved", "total >= reserved"),
        )?;
        fs::write(
            &warehouse,
            fs::read_to_string(&warehouse)?.replace("self.allocation.available = false;", ""),
        )?;
        for (key, function, expected) in [
            (
                "warehouse::orders::claim",
                "warehouse::orders::claim",
                "verified",
            ),
            (
                "0.allocation.available",
                "warehouse::prelude::reserve",
                "failed",
            ),
        ] {
            let result = equivalence::check(
                &proofs.join(key),
                &manifest,
                &features,
                function,
                &bindings[key],
            )?;
            assert_eq!(result["status"], expected, "{key}");
        }
        let caller = dir.join("checkout/src/lib.rs");
        fs::write(
            &caller,
            fs::read_to_string(&caller)?
                .replace(
                    "cart.stock.ready && !cart.duplicate",
                    "cart.stock.ready && cart.duplicate",
                )
                .replace(
                    "fn reject(&self) -> bool {\n        false",
                    "fn reject(&self) -> bool {\n        true",
                )
                .replace("destination.ready = true;", "")
                .replace("stock.unwrap_or(false)", "stock.unwrap_or(true)")
                .replace("self.stock.ready = false;", "self.stock.ready = true;")
                .replace(
                    "batch.units -= 1;",
                    "if batch.units == 1 { batch.units = 0; } else { batch.units -= 2; }",
                )
                .replace("self.total > self.reserved", "self.total >= self.reserved"),
        )?;
        for (key, expected) in [
            ("quantity", "verified"),
            ("exact", "failed"),
            ("typed", "failed"),
        ] {
            let check = equivalence::check(
                &proofs.join(key),
                &manifest,
                &features,
                "ship",
                &bindings[key],
            )?;
            assert_eq!(check["status"], expected, "{key}");
        }
        for (field, expected) in [("0.ready", "verified"), ("1.ready", "failed")] {
            let check = equivalence::check(
                &proofs.join(field),
                &manifest,
                &features,
                "transfer",
                &bindings[field],
            )?;
            assert_eq!(check["status"], expected, "{field}");
        }
        for (key, expected) in [
            ("cart_update", "verified"),
            ("0.stock.ready", "failed"),
            ("0.duplicate", "verified"),
        ] {
            let check = equivalence::check(
                &proofs.join(key),
                &manifest,
                &features,
                "cart_update",
                &bindings[key],
            )?;
            assert_eq!(check["status"], expected, "{key}");
        }
        for name in [
            "observe",
            "inventory",
            "reserve_online",
            "cart_owned",
            "cart_route",
            "stock_option",
            "stock_result",
        ] {
            let stale = equivalence::check(
                &proofs.join(name),
                &manifest,
                &features,
                name,
                &bindings[name],
            )?;
            assert_eq!(stale["status"], "failed");
        }
        Ok(())
    }
}
