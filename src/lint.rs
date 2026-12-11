use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
};

use proc_macro2::Span;
use serde::Serialize;
use syn::{
    Attribute, Block, Expr, ExprCall, Item, ItemFn, ItemMod, Macro, Meta, Path, Stmt, Token,
    UseTree, parse::Parser, punctuated::Punctuated, spanned::Spanned, visit::Visit,
};

#[derive(Serialize, Ord, PartialOrd, Eq, PartialEq)]
struct Diagnostic {
    file: String,
    line: usize,
    column: usize,
    rule: &'static str,
    message: String,
}

struct Findings<'a> {
    file: &'a str,
    diagnostics: Vec<Diagnostic>,
}

impl Findings<'_> {
    fn report(&mut self, span: Span, rule: &'static str, message: impl Into<String>) {
        let start = span.start();
        self.diagnostics.push(Diagnostic {
            file: self.file.to_owned(),
            line: start.line,
            column: start.column + 1,
            rule,
            message: message.into(),
        });
    }
}

enum Target<'a> {
    Oracle(&'a str),
    Model { file: &'a str, function: &'a str },
}

fn targets(args: &[String]) -> Result<Vec<Target<'_>>, Box<dyn Error>> {
    let mut args = args.iter().map(String::as_str);
    let mut targets = Vec::new();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag {
            "--oracle" if !value.is_empty() => targets.push(Target::Oracle(value)),
            "--model" => {
                let (file, function) = value
                    .rsplit_once('#')
                    .filter(|(file, function)| {
                        !file.is_empty() && function.split("::").all(|part| !part.is_empty())
                    })
                    .ok_or("expected --model <source.rs#function>")?;
                targets.push(Target::Model { file, function });
            }
            _ => return Err(format!("invalid lint option: {flag}").into()),
        }
    }
    if targets.is_empty() {
        return Err("lint requires --oracle <source.rs> or --model <source.rs#function>".into());
    }
    Ok(targets)
}

pub fn run(args: &[String]) -> Result<i32, Box<dyn Error>> {
    let mut diagnostics = Vec::new();
    for target in targets(args)? {
        let file = match target {
            Target::Oracle(file) | Target::Model { file, .. } => file,
        };
        let source = fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
        let syntax = syn::parse_file(&source).map_err(|error| format!("{file}: {error}"))?;
        let findings = Findings {
            file,
            diagnostics: Vec::new(),
        };
        let result = match target {
            Target::Oracle(_) => {
                let mut lint = OracleLint {
                    findings,
                    disabled_module: false,
                };
                lint.visit_file(&syntax);
                lint.findings
            }
            Target::Model { function, .. } => {
                let (items, entry) = locate_model(&syntax.items, function).ok_or_else(|| {
                    format!("{file}: expected exactly one inline function named {function}")
                })?;
                let imports = item_imports(items);
                let functions = items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Fn(function) => Some((function.sig.ident.to_string(), function)),
                        _ => None,
                    })
                    .collect();
                let mut lint = ModelLint {
                    findings,
                    imports: vec![imports],
                    functions,
                    visited: BTreeSet::new(),
                };
                lint.visit_function(entry);
                lint.findings
            }
        };
        diagnostics.extend(result.diagnostics);
    }
    diagnostics.sort_unstable();
    diagnostics.dedup();
    println!("{}", serde_json::to_string_pretty(&diagnostics)?);
    Ok(i32::from(!diagnostics.is_empty()))
}

struct OracleLint<'a> {
    findings: Findings<'a>,
    disabled_module: bool,
}

impl<'ast> Visit<'ast> for OracleLint<'_> {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        let inherited = self.disabled_module;
        self.disabled_module |= node.attrs.iter().any(|attr| disabled_cfg(&attr.meta));
        syn::visit::visit_item_mod(self, node);
        self.disabled_module = inherited;
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        let is_test = node.attrs.iter().any(|attr| attr_matches(attr, "test"));
        if is_test
            && (self.disabled_module
                || node
                    .attrs
                    .iter()
                    .any(|attr| attr_matches(attr, "ignore") || disabled_cfg(&attr.meta)))
        {
            self.findings.report(
                node.sig.ident.span(),
                "no-disabled",
                "oracle test is disabled",
            );
        }
        syn::visit::visit_item_fn(self, node);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        if let Some(name) = node.path.segments.last()
            && matches!(
                name.ident.to_string().as_str(),
                "proptest" | "quickcheck" | "prop_state_machine"
            )
        {
            self.findings.report(
                node.path.span(),
                "oracle-property-only",
                format!(
                    "register the history with a Tenkei campaign instead of {}!",
                    name.ident
                ),
            );
        }
        syn::visit::visit_macro(self, node);
    }

    fn visit_attribute(&mut self, node: &'ast Attribute) {
        if attr_matches(node, "quickcheck") {
            self.findings.report(
                node.path().span(),
                "oracle-property-only",
                "register the history with a Tenkei campaign instead of #[quickcheck]",
            );
        }
        syn::visit::visit_attribute(self, node);
    }
}

fn attr_matches(attr: &Attribute, name: &str) -> bool {
    attr.path()
        .segments
        .last()
        .is_some_and(|last| last.ident == name)
}

fn args(meta: &syn::MetaList) -> Option<Punctuated<Meta, Token![,]>> {
    Punctuated::<Meta, Token![,]>::parse_terminated
        .parse2(meta.tokens.clone())
        .ok()
}

fn disabled_cfg(meta: &Meta) -> bool {
    let Meta::List(list) = meta else { return false };
    if !list.path.is_ident("cfg") {
        return false;
    }
    args(list).and_then(|items| {
        if items.len() == 1 {
            cfg_value(&items[0])
        } else {
            None
        }
    }) == Some(false)
}

fn cfg_value(meta: &Meta) -> Option<bool> {
    let Meta::List(list) = meta else { return None };
    let items = args(list)?;
    let name = list.path.get_ident()?.to_string();
    if name == "not" {
        return (items.len() == 1)
            .then(|| cfg_value(&items[0]).map(|value| !value))
            .flatten();
    }
    let decisive = match name.as_str() {
        "any" => true,
        "all" => false,
        _ => return None,
    };
    let mut unknown = false;
    for item in items {
        match cfg_value(&item) {
            Some(value) if value == decisive => return Some(decisive),
            Some(_) => {}
            None => unknown = true,
        }
    }
    (!unknown).then_some(!decisive)
}

fn locate_model<'a>(items: &'a [Item], selector: &str) -> Option<(&'a [Item], &'a ItemFn)> {
    let mut items = items;
    let mut parts = selector.split("::").peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            let mut candidates = items.iter().filter_map(|item| match item {
                Item::Mod(module) if module.ident == part => {
                    module.content.as_ref().map(|(_, items)| items)
                }
                _ => None,
            });
            items = candidates.next()?;
            if candidates.next().is_some() {
                return None;
            }
        } else {
            let mut candidates = items.iter().filter_map(|item| match item {
                Item::Fn(function) if function.sig.ident == part => Some(function),
                _ => None,
            });
            let function = candidates.next()?;
            return candidates.next().is_none().then_some((items, function));
        }
    }
    None
}

type Imports = BTreeMap<String, Vec<String>>;

fn add_import(tree: &UseTree, prefix: &mut Vec<String>, aliases: &mut Imports) {
    match tree {
        UseTree::Path(part) => {
            prefix.push(part.ident.to_string());
            add_import(&part.tree, prefix, aliases);
            prefix.pop();
        }
        UseTree::Name(part) if part.ident == "self" => {
            if let Some(name) = prefix.last() {
                aliases.insert(name.to_owned(), prefix.clone());
            }
        }
        UseTree::Name(part) => {
            let name = part.ident.to_string();
            let mut path = prefix.clone();
            path.push(name.clone());
            aliases.insert(name, path);
        }
        UseTree::Rename(part) => {
            let mut path = prefix.clone();
            if part.ident != "self" {
                path.push(part.ident.to_string());
            }
            aliases.insert(part.rename.to_string(), path);
        }
        UseTree::Group(group) => {
            for tree in &group.items {
                add_import(tree, prefix, aliases);
            }
        }
        UseTree::Glob(_) => {}
    }
}

fn item_imports<'a>(items: impl IntoIterator<Item = &'a Item>) -> Imports {
    let mut imports = Imports::new();
    for item in items {
        if let Item::Use(item) = item {
            add_import(&item.tree, &mut Vec::new(), &mut imports);
        }
    }
    imports
}

struct ModelLint<'a, 'ast> {
    findings: Findings<'a>,
    imports: Vec<Imports>,
    functions: BTreeMap<String, &'ast ItemFn>,
    visited: BTreeSet<String>,
}

impl<'ast> ModelLint<'_, 'ast> {
    fn visit_function(&mut self, function: &'ast ItemFn) {
        if !self.visited.insert(function.sig.ident.to_string()) {
            return;
        }
        let local_imports = self.imports.split_off(1);
        self.visit_block(&function.block);
        self.imports.extend(local_imports);
    }

    fn resolve(&self, path: &Path) -> Vec<String> {
        let mut segments: Vec<_> = path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect();
        if path.leading_colon.is_some() {
            return segments;
        }
        let mut seen = BTreeSet::new();
        while let Some(first) = segments.first() {
            let Some(target) = self.imports.iter().rev().find_map(|scope| scope.get(first)) else {
                break;
            };
            if target.first() == Some(first) {
                segments.splice(..1, target.iter().cloned());
                break;
            }
            if !seen.insert(first.clone()) {
                break;
            }
            segments.splice(..1, target.iter().cloned());
        }
        segments
    }
}

impl<'ast> Visit<'ast> for ModelLint<'_, 'ast> {
    fn visit_block(&mut self, block: &'ast Block) {
        self.imports
            .push(item_imports(block.stmts.iter().filter_map(
                |stmt| match stmt {
                    Stmt::Item(item) => Some(item),
                    _ => None,
                },
            )));
        for stmt in &block.stmts {
            if !matches!(stmt, Stmt::Item(_)) {
                self.visit_stmt(stmt);
            }
        }
        self.imports.pop();
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(callee) = call.func.as_ref()
            && callee.qself.is_none()
        {
            let path = self.resolve(&callee.path);
            let parts: Vec<_> = path.iter().map(String::as_str).collect();
            if ambient(&parts) {
                self.findings.report(
                    callee.path.span(),
                    "pure-model",
                    format!(
                        "move {} into the driver and pass its result as an observation",
                        path.join("::")
                    ),
                );
            } else if let [function] | ["self", function] = parts.as_slice()
                && let Some(function) = self.functions.get(*function)
            {
                self.visit_function(function);
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

fn ambient(parts: &[&str]) -> bool {
    matches!(
        parts,
        ["std", "time", "SystemTime" | "Instant", "now"]
            | ["tokio", "time", "Instant", "now"]
            | ["chrono", "Utc" | "Local", "now"]
            | ["std", "thread", "sleep" | "sleep_ms"]
            | [
                "tokio" | "async_std",
                "time" | "task",
                "sleep" | "sleep_until" | "interval" | "interval_at" | "timeout" | "timeout_at"
            ]
            | ["futures_timer", "Delay", "new"]
            | [
                "std",
                "env",
                "var"
                    | "var_os"
                    | "vars"
                    | "vars_os"
                    | "args"
                    | "args_os"
                    | "current_dir"
                    | "current_exe"
                    | "temp_dir"
            ]
            | [
                "rand",
                "random" | "random_range" | "random_bool" | "random_ratio" | "thread_rng" | "rng"
            ]
            | ["getrandom", "getrandom" | "fill" | "u32" | "u64"]
            | ["std", "fs", ..]
            | ["tokio", "fs", ..]
            | ["std", "net", "TcpStream" | "UdpSocket", "connect" | "bind"]
            | ["std", "process", "Command", "new"]
    )
}
