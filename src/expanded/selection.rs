use super::{Failure, TARGET, TOOLCHAIN, body, compile};
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path, process::Command};
use syn::{PathArguments, visit_mut::VisitMut};

pub(super) struct Selection {
    pub item: String,
    pub arguments: PathArguments,
}

struct LocalPaths<'a>(&'a str);

impl VisitMut for LocalPaths<'_> {
    fn visit_generic_argument_mut(&mut self, argument: &mut syn::GenericArgument) {
        if let syn::GenericArgument::Type(syn::Type::Path(ty)) = argument
            && ty.path.segments.len() == 2
        {
            let kind = ty.path.segments[0].ident.to_string();
            let range = match kind.as_str() {
                "usize" => Some(0..i128::from(u64::MAX) + 1),
                _ => super::scalar::integer_range(&kind),
            };
            if let Some(range) = range {
                let value = match ty.path.segments[1].ident.to_string().as_str() {
                    "MIN" => range.start,
                    "MAX" => range.end - 1,
                    _ => return,
                };
                *argument =
                    syn::GenericArgument::Const(syn::parse_str(&value.to_string()).unwrap());
                return;
            }
        }
        syn::visit_mut::visit_generic_argument_mut(self, argument);
    }

    fn visit_path_mut(&mut self, path: &mut syn::Path) {
        if path.segments.len() > 1 && path.segments[0].ident == self.0 {
            path.segments = std::mem::take(&mut path.segments)
                .into_iter()
                .skip(1)
                .collect();
        }
        syn::visit_mut::visit_path_mut(self, path);
    }
}

fn read(mir: &str, library: &str, definition: &str) -> Result<Selection, Failure> {
    let mut items = body(mir, "probe")?.lines().filter_map(|line| {
        line.trim()
            .strip_prefix("debug selected => ")?
            .strip_suffix(';')
    });
    let item = items
        .next()
        .ok_or("missing selected function in compiler MIR")?;
    let mut path = syn::parse_str::<syn::Path>(item)?;
    let last = path
        .segments
        .pop()
        .ok_or("missing selected function name")?
        .into_value();
    if items.next().is_some()
        || path.segments.first().is_none_or(|s| s.ident != library)
        || last.ident != definition.rsplit("::").next().unwrap()
        || last.arguments.is_none()
    {
        return Err("ambiguous or unexpected generic selection".into());
    }
    let mut arguments = last.arguments;
    LocalPaths(library).visit_path_arguments_mut(&mut arguments);
    Ok(Selection {
        item: item.into(),
        arguments,
    })
}

pub(super) fn resolve(
    root: &Path,
    manifest: &Path,
    function: &str,
    definition: &str,
) -> Result<Selection, Failure> {
    let mut search = BTreeSet::new();
    let mut library = None;
    for line in fs::read_to_string(root.join("selection.jsonl"))?.lines() {
        let artifact: Value = serde_json::from_str(line)?;
        if artifact["reason"] != "compiler-artifact" {
            continue;
        }
        for file in artifact["filenames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let path = Path::new(file);
            if let Some(dir) = path.parent() {
                search.insert(dir.to_owned());
            }
            if path.extension().is_some_and(|ext| ext == "rmeta")
                && artifact["manifest_path"].as_str().map(Path::new) == Some(manifest)
            {
                let name = artifact["target"]["name"]
                    .as_str()
                    .ok_or("missing crate name")?;
                if library
                    .replace((name.to_owned(), file.to_owned()))
                    .is_some()
                {
                    return Err("ambiguous root crate metadata".into());
                }
            }
        }
    }
    let (name, metadata) = library.ok_or("missing root crate metadata")?;
    let source = root.join("selection.rs");
    let mir = root.join("selection.mir");
    fs::write(
        &source,
        format!(
            "pub fn probe() {{ let selected = {{ use ::original::*; ::original::{function} }}; ::std::hint::black_box(selected); }}"
        ),
    )?;
    let mut command = Command::new("rustup");
    command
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
            "--extern",
        ])
        .arg(format!("original={metadata}"));
    for dir in search {
        command
            .arg("-L")
            .arg(format!("dependency={}", dir.display()));
    }
    compile(command.arg("-o").arg(&mir).arg(source))?;
    read(&fs::read_to_string(mir)?, &name, definition)
}
