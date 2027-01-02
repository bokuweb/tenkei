//! Follow a model through the functions, types and statics of its file.

use super::{EffectLint, EffectScope, Imports, ambient, item_imports, resolve, unparen};
use proc_macro2::{TokenStream, TokenTree};
use quote::quote;
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Block, Expr, GenericArgument, ImplItem, Item, Macro, Member, Pat, PathArguments, ReturnType,
    Signature, Stmt, Type, UnOp, spanned::Spanned, visit::Visit, visit_mut::VisitMut,
};

/// The types whose methods matter here.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Ty {
    /// A type from the same file, by its path from the crate root.
    Local(Vec<String>),
    /// A standard hash table. Its iteration order differs between two values.
    Hash,
    FilePath,
}

struct Callable<'ast> {
    module: Vec<String>,
    owner: Option<Vec<String>>,
    sig: &'ast Signature,
    body: &'ast Block,
}

struct Global<'ast> {
    module: Vec<String>,
    /// Whether code can change the value, so that one history affects the next.
    stateful: bool,
    value: Value<'ast>,
}

#[derive(Clone)]
enum Value<'ast> {
    Expr(&'ast Expr),
    Tokens(TokenStream),
}

enum Found {
    Local(Vec<String>),
    External(Vec<String>),
}

#[derive(Default)]
pub(super) struct Program<'ast> {
    modules: BTreeMap<Vec<String>, Imports>,
    types: BTreeSet<Vec<String>>,
    /// Several functions share a path if only one of them is compiled.
    functions: BTreeMap<Vec<String>, Vec<Callable<'ast>>>,
    fields: BTreeMap<(Vec<String>, String), Ty>,
    globals: BTreeMap<Vec<String>, Global<'ast>>,
    visited: BTreeSet<Vec<String>>,
    /// The module and the `Self` type of the function that is being read.
    module: Vec<String>,
    owner: Option<Vec<String>>,
}

fn child(path: &[String], name: impl ToString) -> Vec<String> {
    [path, &[name.to_string()]].concat()
}

/// Whether the type lets a shared reference change its value.
fn interior_mutability(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Group(group) => interior_mutability(group.stream()),
        TokenTree::Ident(name) => {
            let name = name.to_string();
            name.starts_with("Atomic")
                || [
                    "Mutex",
                    "RwLock",
                    "RefCell",
                    "Cell",
                    "UnsafeCell",
                    "DashMap",
                ]
                .contains(&name.as_str())
        }
        _ => false,
    })
}

/// Read the statics in `thread_local!` and `lazy_static!`.
fn macro_statics(mac: &Macro) -> Vec<(proc_macro2::Ident, bool, TokenStream)> {
    if !mac
        .path
        .segments
        .last()
        .is_some_and(|s| s.ident == "thread_local" || s.ident == "lazy_static")
    {
        return Vec::new();
    }
    let tokens: Vec<_> = mac.tokens.clone().into_iter().collect();
    tokens
        .split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ';'))
        .filter_map(|item| {
            let keyword = |t: &TokenTree, word| matches!(t, TokenTree::Ident(i) if i == word);
            let start = item.iter().position(|t| keyword(t, "static"))? + 1;
            let start = start + usize::from(keyword(item.get(start)?, "ref"));
            let TokenTree::Ident(name) = item.get(start)? else {
                return None;
            };
            let rest: TokenStream = item[start..].iter().cloned().collect();
            Some((name.clone(), interior_mutability(rest.clone()), rest))
        })
        .collect()
}

impl<'ast> Program<'ast> {
    pub(super) fn new(items: &'ast [Item], module: &str) -> Self {
        let mut program = Self::default();
        let mut structs = Vec::new();
        let mut impls = Vec::new();
        program.index(Vec::new(), items, &mut structs, &mut impls);
        // Imports can only be followed once every module is known.
        for (module, item) in impls {
            let Some(Ty::Local(owner)) = program.ty(&item.self_ty, &module, None) else {
                continue;
            };
            for member in &item.items {
                if let ImplItem::Fn(function) = member {
                    program
                        .functions
                        .entry(child(&owner, &function.sig.ident))
                        .or_default()
                        .push(Callable {
                            module: module.clone(),
                            owner: Some(owner.clone()),
                            sig: &function.sig,
                            body: &function.block,
                        });
                }
            }
        }
        for (module, owner, name, ty) in structs {
            if let Some(ty) = program.ty(ty, &module, Some(&owner)) {
                program.fields.insert((owner, name), ty);
            }
        }
        program.module = module
            .rsplit_once("::")
            .map(|(module, _)| module.split("::").map(str::to_owned).collect())
            .unwrap_or_default();
        program
    }

    #[allow(clippy::type_complexity)]
    fn index(
        &mut self,
        module: Vec<String>,
        items: &'ast [Item],
        structs: &mut Vec<(Vec<String>, Vec<String>, String, &'ast Type)>,
        impls: &mut Vec<(Vec<String>, &'ast syn::ItemImpl)>,
    ) {
        let mut imports = item_imports(items);
        for item in items {
            match item {
                Item::Mod(item) => {
                    if let Some((_, items)) = &item.content {
                        self.index(child(&module, &item.ident), items, structs, impls);
                    }
                }
                Item::Fn(item) => {
                    self.functions
                        .entry(child(&module, &item.sig.ident))
                        .or_default()
                        .push(Callable {
                            module: module.clone(),
                            owner: None,
                            sig: &item.sig,
                            body: &item.block,
                        });
                }
                Item::Struct(item) => {
                    let owner = child(&module, &item.ident);
                    for (i, field) in item.fields.iter().enumerate() {
                        let name = field
                            .ident
                            .as_ref()
                            .map_or(i.to_string(), |n| n.to_string());
                        structs.push((module.clone(), owner.clone(), name, &field.ty));
                    }
                    self.types.insert(owner);
                }
                Item::Enum(item) => {
                    self.types.insert(child(&module, &item.ident));
                }
                Item::Type(item) => {
                    if let Type::Path(target) = &*item.ty {
                        let names = target.path.segments.iter().map(|s| s.ident.to_string());
                        imports.insert(item.ident.to_string(), names.collect());
                    }
                }
                Item::Impl(item) => impls.push((module.clone(), item)),
                Item::Static(item) => {
                    let ty = &item.ty;
                    let stateful = matches!(item.mutability, syn::StaticMutability::Mut(_))
                        || interior_mutability(quote!(#ty));
                    self.global(&module, &item.ident, stateful, Value::Expr(&item.expr));
                }
                Item::Const(item) => {
                    self.global(&module, &item.ident, false, Value::Expr(&item.expr));
                }
                Item::Macro(item) => {
                    for (name, stateful, rest) in macro_statics(&item.mac) {
                        self.global(&module, &name, stateful, Value::Tokens(rest));
                    }
                }
                _ => {}
            }
        }
        self.modules.entry(module).or_default().append(&mut imports);
    }

    fn global(
        &mut self,
        module: &[String],
        name: &proc_macro2::Ident,
        stateful: bool,
        value: Value<'ast>,
    ) {
        self.globals.insert(
            child(module, name),
            Global {
                module: module.to_vec(),
                stateful,
                value,
            },
        );
    }

    fn known(&self, path: &[String]) -> bool {
        self.functions.contains_key(path)
            || self.globals.contains_key(path)
            || self.types.contains(path)
            || path
                .split_last()
                .is_some_and(|(_, ty)| self.types.contains(ty))
    }

    /// Find what a path means inside `module`, through re-exports and glob imports.
    fn find(&self, module: &[String], path: Vec<String>, owner: Option<&[String]>) -> Found {
        self.follow(module, path, owner, 8)
            .unwrap_or_else(Found::External)
    }

    /// An error holds a path that names nothing in this file and no known effect.
    fn follow(
        &self,
        module: &[String],
        path: Vec<String>,
        owner: Option<&[String]>,
        depth: usize,
    ) -> Result<Found, Vec<String>> {
        let Some((first, rest)) = path.split_first().filter(|_| depth > 0) else {
            return Err(path);
        };
        let (mut base, mut rest) = match first.as_str() {
            "<local>" | "self" => (module.to_vec(), rest),
            "crate" => (Vec::new(), rest),
            "Self" => match owner {
                Some(owner) => (owner.to_vec(), rest),
                None => return Err(path),
            },
            _ => (module.to_vec(), &path[..]),
        };
        while let Some((name, tail)) = rest.split_first()
            && (name == "super" || self.modules.contains_key(&child(&base, name)))
        {
            if name == "super" {
                base.pop();
            } else {
                base.push(name.clone());
            }
            rest = tail;
        }
        let whole = [&base[..], rest].concat();
        if self.known(&whole) {
            return Ok(Found::Local(whole));
        }
        // An item inside a function hides an import of the same name.
        let hidden = first == "<local>" && base == module;
        let Some(imports) = self.modules.get(&base).filter(|_| !hidden) else {
            return Err(path);
        };
        if let Some(target) = rest.first().and_then(|name| imports.get(name))
            && target.first() != rest.first()
            && target.first().is_some_and(|name| name != "<local>")
        {
            let target = [target, &rest[1..]].concat();
            return self.follow(&base, target, owner, depth - 1);
        }
        let parts: Vec<_> = path.iter().map(String::as_str).collect();
        if recognized(&parts) {
            return Ok(Found::External(path));
        }
        imports
            .iter()
            .filter(|(name, _)| name.starts_with('*'))
            .find_map(|(_, prefix)| {
                let target = [prefix.as_slice(), rest].concat();
                self.follow(&base, target, owner, depth - 1).ok()
            })
            .ok_or_else(|| {
                // A name that another module imports keeps its full path.
                match rest.first().and_then(|name| imports.get(name)) {
                    Some(target) => [target, &rest[1..]].concat(),
                    None => path.clone(),
                }
            })
    }

    fn ty(&self, ty: &Type, module: &[String], owner: Option<&[String]>) -> Option<Ty> {
        match ty {
            Type::Reference(ty) => self.ty(&ty.elem, module, owner),
            Type::Paren(ty) => self.ty(&ty.elem, module, owner),
            Type::Path(ty) => {
                let last = ty.path.segments.last()?;
                let arguments: Vec<_> = match &last.arguments {
                    PathArguments::AngleBracketed(list) => list
                        .args
                        .iter()
                        .filter_map(|arg| match arg {
                            GenericArgument::Type(ty) => Some(ty),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let path = resolve(&ty.path, std::slice::from_ref(self.modules.get(module)?));
                let path = match self.find(module, path, owner) {
                    Found::Local(path) => {
                        return self.types.contains(&path).then_some(Ty::Local(path));
                    }
                    Found::External(path) => path,
                };
                let parts: Vec<_> = path.iter().map(String::as_str).collect();
                // A third argument names another hasher, which can be deterministic.
                match hash_table(&parts) {
                    Some(limit) => return (arguments.len() <= limit).then_some(Ty::Hash),
                    None if file_path(&parts) => return Some(Ty::FilePath),
                    None => {}
                }
                let inner = self.ty(arguments.first()?, module, owner)?;
                match *parts.last()? {
                    "Box" | "Rc" | "Arc" => Some(inner),
                    "Option" | "Result" | "RefCell" | "Mutex" | "RwLock" => {
                        (inner != Ty::Hash).then_some(inner)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Whether the checks here know this external path, which confirms a glob import.
fn recognized(parts: &[&str]) -> bool {
    let known = |parts: &[&str]| hash_table(parts).is_some() || file_path(parts);
    let owner = parts.split_last().is_some_and(|(_, owner)| known(owner));
    ambient(parts) || unstable(parts) || known(parts) || owner
}

/// The number of type arguments that a standard hash table has without a hasher.
fn hash_table(parts: &[&str]) -> Option<usize> {
    match parts {
        ["std", "collections", "HashMap"] | ["std", "collections", "hash_map", "HashMap"] => {
            Some(2)
        }
        ["std", "collections", "HashSet"] | ["std", "collections", "hash_set", "HashSet"] => {
            Some(1)
        }
        _ => None,
    }
}

fn file_path(parts: &[&str]) -> bool {
    matches!(parts, ["std", "path", "Path" | "PathBuf"])
}

/// Results that differ between runs or machines without a clock or I/O.
fn unstable(parts: &[&str]) -> bool {
    matches!(
        parts,
        ["std", "thread", "current" | "available_parallelism"]
            | ["std", "collections", "hash_map", "RandomState", "new"]
            | ["std", "hash", "RandomState", "new"]
    )
}

const SEQUENCES: &[&str] = &["Vec", "VecDeque", "String"];

fn sequence(ty: &Type) -> bool {
    matches!(ty, Type::Path(ty) if ty.path.segments.last().is_some_and(|s| SEQUENCES.iter().any(|name| s.ident == name)))
}

impl<'ast> EffectLint<'_, 'ast> {
    pub(super) fn program(&self) -> Option<&Program<'ast>> {
        match &self.scope {
            EffectScope::Model(program) => Some(program),
            EffectScope::Domain => None,
        }
    }

    fn found(&self, path: &syn::Path) -> Option<Found> {
        let program = self.program()?;
        let path = resolve(path, &self.imports);
        Some(program.find(&program.module, path, program.owner.as_deref()))
    }

    pub(super) fn visit_model(&mut self, name: &str) {
        let program = self.program().expect("a model scope");
        let path = child(&program.module, name);
        self.visit_callable(&path);
    }

    /// Read each function once, in the context of its own module.
    fn visit_callable(&mut self, path: &[String]) {
        let EffectScope::Model(program) = &mut self.scope else {
            return;
        };
        if !program.visited.insert(path.to_vec()) {
            return;
        }
        let Some(callables) = program.functions.get(path) else {
            return;
        };
        let bodies: Vec<_> = callables
            .iter()
            .map(|c| (c.module.clone(), c.owner.clone(), c.sig, c.body))
            .collect();
        for (module, owner, sig, body) in bodies {
            self.within(module, owner, |lint| lint.visit_body(sig, body));
        }
    }

    fn within(
        &mut self,
        module: Vec<String>,
        owner: Option<Vec<String>>,
        visit: impl FnOnce(&mut Self),
    ) {
        let EffectScope::Model(program) = &mut self.scope else {
            return;
        };
        let imports = program.modules.get(&module).cloned().unwrap_or_default();
        let outer = (
            std::mem::replace(&mut program.module, module),
            std::mem::replace(&mut program.owner, owner),
        );
        let imports = std::mem::replace(&mut self.imports, vec![imports]);
        let bindings = std::mem::take(&mut self.bindings);
        visit(self);
        self.bindings = bindings;
        self.imports = imports;
        if let EffectScope::Model(program) = &mut self.scope {
            (program.module, program.owner) = outer;
        }
    }

    pub(super) fn model_reference(&mut self, callee: &syn::Path) {
        match self.found(callee) {
            Some(Found::External(path)) => {
                let parts: Vec<_> = path.iter().map(String::as_str).collect();
                if ambient(&parts) || unstable(&parts) {
                    self.findings.report(
                        callee.span(),
                        "pure-model",
                        format!(
                            "move {} into the driver and pass its result as an observation",
                            path.join("::")
                        ),
                    );
                }
            }
            Some(Found::Local(path)) => {
                self.visit_global(callee, &path);
                self.visit_callable(&path);
            }
            None => {}
        }
    }

    fn visit_global(&mut self, name: &syn::Path, path: &[String]) {
        let EffectScope::Model(program) = &mut self.scope else {
            return;
        };
        let Some(global) = program.globals.get(path) else {
            return;
        };
        if global.stateful {
            self.shared_state(name.span(), path.last().map_or("", String::as_str));
        } else if program.visited.insert(path.to_vec()) {
            let (module, value) = (global.module.clone(), global.value.clone());
            self.within(module, None, |lint| {
                lint.bindings.push(BTreeMap::new());
                match value {
                    Value::Expr(value) => lint.visit_expr(value),
                    Value::Tokens(tokens) => lint.tokens(tokens),
                }
            });
        }
    }

    fn shared_state(&mut self, span: proc_macro2::Span, name: &str) {
        self.findings.report(
            span,
            "pure-model",
            format!("{name} keeps its value between histories. Create this state inside the model"),
        );
    }

    /// A static inside a function also outlives the call.
    pub(super) fn local_statics(&mut self, stmt: &Stmt) {
        if self.program().is_none() {
            return;
        }
        match stmt {
            Stmt::Item(Item::Static(item)) => {
                let ty = &item.ty;
                if matches!(item.mutability, syn::StaticMutability::Mut(_))
                    || interior_mutability(quote!(#ty))
                {
                    self.shared_state(item.ident.span(), &item.ident.to_string());
                }
            }
            Stmt::Item(Item::Macro(syn::ItemMacro { mac, .. }))
            | Stmt::Macro(syn::StmtMacro { mac, .. }) => {
                for (name, stateful, _) in macro_statics(mac) {
                    if stateful {
                        self.shared_state(name.span(), &name.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    /// The type of a written type inside the current function.
    pub(super) fn written_ty(&self, ty: &Type) -> Option<Ty> {
        let program = self.program()?;
        program.ty(ty, &program.module, program.owner.as_deref())
    }

    pub(super) fn owner_ty(&self) -> Option<Ty> {
        self.program()?.owner.clone().map(Ty::Local)
    }

    fn returned(&self, path: &[String]) -> Option<Ty> {
        let program = self.program()?;
        let callable = program.functions.get(path)?.first()?;
        let ReturnType::Type(_, ty) = &callable.sig.output else {
            return None;
        };
        program.ty(ty, &callable.module, callable.owner.as_deref())
    }

    pub(super) fn expr_ty(&self, expr: &Expr) -> Option<Ty> {
        let program = self.program()?;
        // A variant belongs to its enum.
        let named = |path: Vec<String>| {
            if program.types.contains(&path) {
                return Some(Ty::Local(path));
            }
            let (_, parent) = path.split_last()?;
            program
                .types
                .contains(parent)
                .then(|| Ty::Local(parent.to_vec()))
        };
        match unparen(expr) {
            Expr::Path(path) => {
                if let Some(name) = path.path.get_ident()
                    && let Some(ty) = self.bound(&name.to_string())
                {
                    return ty.clone();
                }
                match self.found(&path.path)? {
                    Found::Local(path) => named(path),
                    Found::External(_) => None,
                }
            }
            Expr::Struct(value) => match self.found(&value.path)? {
                Found::Local(path) => named(path),
                Found::External(_) => None,
            },
            Expr::Call(call) => {
                let Expr::Path(callee) = unparen(&call.func) else {
                    return None;
                };
                match self.found(&callee.path)? {
                    Found::Local(path) if program.functions.contains_key(&path) => {
                        self.returned(&path)
                    }
                    Found::Local(path) => named(path),
                    Found::External(path) => {
                        let parts: Vec<_> = path.iter().map(String::as_str).collect();
                        let (constructor, ty) = parts.split_last()?;
                        if hash_table(ty).is_some()
                            && ["new", "from", "with_capacity", "default", "from_iter"]
                                .contains(constructor)
                        {
                            Some(Ty::Hash)
                        } else {
                            file_path(ty).then_some(Ty::FilePath)
                        }
                    }
                }
            }
            Expr::MethodCall(call) => {
                let receiver = self.expr_ty(&call.receiver);
                if let Some(Ty::Local(ty)) = &receiver {
                    let method = child(ty, &call.method);
                    if program.functions.contains_key(&method) {
                        return self.returned(&method);
                    }
                }
                match call.method.to_string().as_str() {
                    "clone" | "to_owned" | "as_ref" | "as_mut" | "borrow" | "borrow_mut"
                    | "unwrap" | "expect" | "lock" => receiver,
                    "collect" => self.written_ty(turbofish(call)?),
                    _ => None,
                }
            }
            Expr::Field(field) => {
                let Ty::Local(owner) = self.expr_ty(&field.base)? else {
                    return None;
                };
                let name = match &field.member {
                    Member::Named(name) => name.to_string(),
                    Member::Unnamed(index) => index.index.to_string(),
                };
                program.fields.get(&(owner, name)).cloned()
            }
            Expr::Reference(value) => self.expr_ty(&value.expr),
            Expr::Unary(value) if matches!(value.op, UnOp::Deref(_)) => self.expr_ty(&value.expr),
            Expr::Try(value) => self.expr_ty(&value.expr),
            _ => None,
        }
    }

    /// The type of a local variable, or nothing if no variable has this name.
    fn bound(&self, name: &str) -> Option<&Option<Ty>> {
        self.bindings.iter().rev().find_map(|scope| scope.get(name))
    }

    pub(super) fn model_method(&mut self, call: &'ast syn::ExprMethodCall) {
        let receiver = self.expr_ty(&call.receiver);
        let name = call.method.to_string();
        if let Some(Ty::Local(ty)) = &receiver {
            self.visit_callable(&child(ty, &name));
            return;
        }
        let reads_files = matches!(
            name.as_str(),
            "exists"
                | "try_exists"
                | "is_file"
                | "is_dir"
                | "is_symlink"
                | "metadata"
                | "symlink_metadata"
                | "read_dir"
                | "read_link"
                | "canonicalize"
        );
        if receiver == Some(Ty::FilePath) && reads_files {
            self.findings.report(
                call.method.span(),
                "pure-model",
                format!("{name}() reads the file system. Pass its result as an observation"),
            );
        }
        let picks = matches!(name.as_str(), "next" | "last" | "nth" | "position")
            || name == "collect" && turbofish(call).is_some_and(sequence);
        if picks && let Some(source) = self.hash_order(&call.receiver) {
            self.unordered(source);
        }
    }

    /// A value whose declared type keeps the order of the items.
    pub(super) fn ordered_value(&mut self, ty: &Type, value: &'ast Expr) {
        if self.program().is_some()
            && sequence(ty)
            && let Expr::MethodCall(call) = unparen(value)
            && call.method == "collect"
            && turbofish(call).is_none()
            && let Some(source) = self.hash_order(&call.receiver)
        {
            self.unordered(source);
        }
    }

    pub(super) fn ordered_loop(&mut self, node: &'ast syn::ExprForLoop) {
        struct Appends(bool);
        impl<'ast> Visit<'ast> for Appends {
            fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
                self.0 |= ["push", "push_back", "push_str", "push_front"]
                    .iter()
                    .any(|name| call.method == name);
                syn::visit::visit_expr_method_call(self, call);
            }
        }
        if self.program().is_none() {
            return;
        }
        let mut appends = Appends(false);
        appends.visit_block(&node.body);
        if appends.0 {
            let source = (self.expr_ty(&node.expr) == Some(Ty::Hash))
                .then(|| node.expr.span())
                .or_else(|| self.hash_order(&node.expr));
            if let Some(source) = source {
                self.unordered(source);
            }
        }
    }

    /// Where an iterator takes its items from a hash table in table order.
    fn hash_order(&self, iterator: &Expr) -> Option<proc_macro2::Span> {
        let Expr::MethodCall(call) = unparen(iterator) else {
            return None;
        };
        let starts = matches!(
            call.method.to_string().as_str(),
            "iter"
                | "iter_mut"
                | "into_iter"
                | "keys"
                | "values"
                | "values_mut"
                | "into_keys"
                | "into_values"
                | "drain"
        );
        if starts && self.expr_ty(&call.receiver) == Some(Ty::Hash) {
            return Some(call.method.span());
        }
        let keeps_order = matches!(
            call.method.to_string().as_str(),
            "map"
                | "filter"
                | "filter_map"
                | "flat_map"
                | "flatten"
                | "cloned"
                | "copied"
                | "enumerate"
                | "inspect"
                | "chain"
                | "zip"
                | "rev"
                | "skip"
                | "take"
        );
        keeps_order.then(|| self.hash_order(&call.receiver))?
    }

    fn unordered(&mut self, span: proc_macro2::Span) {
        if !self.sorts {
            self.findings.report(
                span,
                "pure-model",
                "the order of a hash table differs between runs. Use a BTreeMap or sort the items",
            );
        }
    }
}

/// Whether a body sorts anything, which can restore a stable order.
pub(super) fn sorts(body: &Block) -> bool {
    struct Sorts(bool);
    impl<'ast> Visit<'ast> for Sorts {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.0 |= call.method.to_string().starts_with("sort");
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut sorts = Sorts(false);
    sorts.visit_block(body);
    sorts.0
}

fn turbofish(call: &syn::ExprMethodCall) -> Option<&Type> {
    match call.turbofish.as_ref()?.args.first()? {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    }
}

/// The names in a pattern with the type of a variable that has one.
pub(super) fn typed_names(pattern: &Pat, ty: Option<Ty>) -> BTreeMap<String, Option<Ty>> {
    let mut names: BTreeMap<_, _> = super::pattern_names(pattern)
        .into_iter()
        .map(|name| (name, None))
        .collect();
    let mut whole = pattern;
    while let Pat::Type(syn::PatType { pat, .. }) | Pat::Reference(syn::PatReference { pat, .. }) =
        whole
    {
        whole = pat;
    }
    if let Pat::Ident(name) = whole {
        names.insert(name.ident.to_string(), ty);
    }
    names
}

/// Replace macros with their arguments where these are expressions that `wanted` accepts.
pub(super) fn expand_macros(file: &mut syn::File, wanted: fn(&Expr) -> bool) {
    struct Expand(fn(&Expr) -> bool);
    impl Expand {
        fn arguments(&self, mac: &Macro) -> Option<Expr> {
            if super::inert(mac) || mac.tokens.is_empty() {
                return None;
            }
            let tokens = &mac.tokens;
            syn::parse2(quote!([#tokens])).ok().filter(self.0)
        }
    }
    impl VisitMut for Expand {
        fn visit_expr_mut(&mut self, expr: &mut Expr) {
            if let Expr::Macro(mac) = expr
                && let Some(arguments) = self.arguments(&mac.mac)
            {
                *expr = arguments;
            }
            syn::visit_mut::visit_expr_mut(self, expr);
        }
        fn visit_stmt_mut(&mut self, stmt: &mut Stmt) {
            if let Stmt::Macro(mac) = stmt
                && let Some(arguments) = self.arguments(&mac.mac)
            {
                *stmt = Stmt::Expr(arguments, mac.semi_token);
            }
            syn::visit_mut::visit_stmt_mut(self, stmt);
        }
    }
    Expand(wanted).visit_file_mut(file);
}
