use std::collections::{BTreeMap, BTreeSet};

use syn::{
    BinOp, Block, Expr, Fields, FnArg, GenericParam, Item, Pat, Signature, Stmt, UseTree,
    ext::IdentExt,
    visit::{self, Visit},
};

type Name = Vec<String>;

#[derive(Clone, Default)]
pub(super) struct Aliases {
    names: BTreeMap<String, BTreeSet<Name>>,
    glob: bool,
}

impl Aliases {
    fn add_tree(&mut self, tree: &UseTree, prefix: &[String]) {
        let target = |ident: &syn::Ident| {
            if ident == "self" && !prefix.is_empty() {
                prefix.to_vec()
            } else {
                [prefix, &[ident.unraw().to_string()]].concat()
            }
        };
        match tree {
            UseTree::Path(path) => self.add_tree(&path.tree, &target(&path.ident)),
            UseTree::Group(group) => {
                for item in &group.items {
                    self.add_tree(item, prefix);
                }
            }
            UseTree::Name(name) => {
                let path = target(&name.ident);
                if let Some(alias) = path.last() {
                    self.names.entry(alias.clone()).or_default().insert(path);
                }
            }
            UseTree::Rename(rename) => {
                self.names
                    .entry(rename.rename.unraw().to_string())
                    .or_default()
                    .insert(target(&rename.ident));
            }
            UseTree::Glob(_) => self.glob = true,
        }
    }

    fn add_use(&mut self, item: &syn::ItemUse) {
        if item.leading_colon.is_some() {
            self.add_tree(&item.tree, &["::".into()]);
        } else {
            self.add_tree(&item.tree, &[]);
        }
    }

    pub(super) fn unique(&self, alias: &str) -> Option<&[String]> {
        let names = self.names.get(alias)?;
        (names.len() == 1).then(|| names.first().expect("one alias").as_slice())
    }

    fn contains(&self, alias: &str) -> bool {
        self.names.contains_key(alias)
    }
}

pub(super) fn imports(items: &[Item]) -> Aliases {
    let mut aliases = Aliases::default();
    for item in items {
        if let Item::Use(item) = item {
            aliases.add_use(item);
        }
    }
    aliases
}

pub(super) struct Reference {
    pub path: Name,
}

enum Namespace {
    Value,
    Type,
}

#[derive(Default)]
struct Scope {
    values: BTreeSet<String>,
    types: BTreeSet<String>,
    imports: Aliases,
}

impl Scope {
    fn declare(&mut self, namespace: Namespace, name: &syn::Ident) {
        match namespace {
            Namespace::Value => &mut self.values,
            Namespace::Type => &mut self.types,
        }
        .insert(name.unraw().to_string());
    }

    fn shadows(&self, namespace: &Namespace, name: &str) -> bool {
        match namespace {
            Namespace::Value => self.values.contains(name),
            Namespace::Type => self.types.contains(name),
        }
    }

    fn bind(&mut self, pattern: &Pat) {
        struct Bindings<'a>(&'a mut BTreeSet<String>);
        impl<'ast> Visit<'ast> for Bindings<'_> {
            fn visit_pat_ident(&mut self, ident: &'ast syn::PatIdent) {
                self.0.insert(ident.ident.unraw().to_string());
                visit::visit_pat_ident(self, ident);
            }
        }
        Bindings(&mut self.values).visit_pat(pattern);
    }
}

struct References<'a> {
    scopes: Vec<Scope>,
    references: Vec<Reference>,
    self_type: Option<&'a [String]>,
    local_module_depth: usize,
}

pub(super) fn references(
    signature: &Signature,
    body: &Block,
    self_type: Option<&[String]>,
    local_module_depth: usize,
) -> Vec<Reference> {
    let mut collector = References {
        scopes: vec![],
        references: vec![],
        self_type,
        local_module_depth,
    };
    collector.visit_function(signature, body);
    collector.references
}

impl References<'_> {
    fn scope(&mut self, body: impl FnOnce(&mut Self)) {
        self.scopes.push(Scope::default());
        body(self);
        self.scopes.pop();
    }

    fn bind(&mut self, pattern: &Pat) {
        self.scopes
            .last_mut()
            .expect("a function scope")
            .bind(pattern);
    }

    fn visit_function(&mut self, signature: &Signature, body: &Block) {
        self.scope(|this| {
            for input in &signature.inputs {
                if let FnArg::Typed(argument) = input {
                    this.bind(&argument.pat);
                }
            }
            for generic in &signature.generics.params {
                let (namespace, identifier) = match generic {
                    GenericParam::Type(parameter) => (Namespace::Type, &parameter.ident),
                    GenericParam::Const(parameter) => (Namespace::Value, &parameter.ident),
                    GenericParam::Lifetime(_) => continue,
                };
                this.scopes
                    .last_mut()
                    .expect("function scope")
                    .declare(namespace, identifier);
            }
            this.visit_block(body);
        });
    }

    fn path(&mut self, mut parts: Name) {
        let Some(first) = parts.first() else { return };
        if first == "Self" {
            if let Some(ty) = self.self_type {
                self.add_path([ty, &parts[1..]].concat());
            }
            return;
        }
        if matches!(first.as_str(), "crate" | "self" | "super") {
            self.add_path(parts);
            return;
        }

        let namespace = if parts.len() == 1 {
            Namespace::Value
        } else {
            Namespace::Type
        };
        for scope in self.scopes.iter().rev() {
            if scope.shadows(&namespace, first) {
                return;
            }
            if scope.imports.contains(first) {
                let mut seen = BTreeSet::new();
                loop {
                    let first = &parts[0];
                    if !scope.imports.contains(first) {
                        break;
                    }
                    if !seen.insert(first.clone()) {
                        return;
                    }
                    let Some(imported) = scope.imports.unique(first) else {
                        return;
                    };
                    let rooted = imported.first() == Some(first);
                    parts = [imported, &parts[1..]].concat();
                    if rooted {
                        break;
                    }
                }
                self.add_path(parts);
                return;
            }
            // A glob in a block can introduce a binding which shadows an
            // enclosing name. Without resolving it, do not guess that name.
            if scope.imports.glob {
                return;
            }
        }
        self.add_path(parts);
    }

    fn add_path(&mut self, mut path: Name) {
        if self.local_module_depth > 0 && path.first().is_none_or(|head| head != "crate") {
            let parents = path.iter().take_while(|part| *part == "super").count();
            if parents < self.local_module_depth {
                // A function-local module has no crate-level symbol path.
                return;
            }
            path.drain(..self.local_module_depth);
            if parents == self.local_module_depth {
                path.insert(0, "self".into());
            }
        }
        self.references.push(Reference { path });
    }

    fn condition(&mut self, expression: &Expr) {
        match expression {
            Expr::Binary(binary) if matches!(binary.op, BinOp::And(_)) => {
                self.condition(&binary.left);
                self.condition(&binary.right);
            }
            Expr::Let(binding) => {
                self.visit_expr(&binding.expr);
                self.bind(&binding.pat);
            }
            _ => self.visit_expr(expression),
        }
    }
}

impl<'ast> Visit<'ast> for References<'_> {
    fn visit_block(&mut self, block: &'ast Block) {
        self.scope(|this| {
            // Rust block items and imports are visible throughout the block.
            for statement in &block.stmts {
                let Stmt::Item(item) = statement else {
                    continue;
                };
                let scope = this.scopes.last_mut().expect("block scope");
                let (namespace, identifier) = match item {
                    Item::Use(item) => {
                        scope.imports.add_use(item);
                        continue;
                    }
                    Item::Fn(item) => (Namespace::Value, &item.sig.ident),
                    Item::Const(item) => (Namespace::Value, &item.ident),
                    Item::Static(item) => (Namespace::Value, &item.ident),
                    Item::Mod(item) => (Namespace::Type, &item.ident),
                    Item::Struct(item) => {
                        if !matches!(item.fields, Fields::Named(_)) {
                            scope.declare(Namespace::Value, &item.ident);
                        }
                        (Namespace::Type, &item.ident)
                    }
                    Item::Enum(item) => (Namespace::Type, &item.ident),
                    Item::Type(item) => (Namespace::Type, &item.ident),
                    Item::Union(item) => (Namespace::Type, &item.ident),
                    Item::Trait(item) => (Namespace::Type, &item.ident),
                    Item::TraitAlias(item) => (Namespace::Type, &item.ident),
                    Item::ExternCrate(item) => (
                        Namespace::Type,
                        item.rename.as_ref().map_or(&item.ident, |(_, name)| name),
                    ),
                    _ => continue,
                };
                scope.declare(namespace, identifier);
            }
            visit::visit_block(this, block);
        });
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        self.visit_function(&function.sig, &function.block);
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let Some((_, items)) = &module.content else {
            return;
        };
        let mut nested = Self {
            scopes: vec![Scope {
                imports: imports(items),
                ..Scope::default()
            }],
            references: Vec::new(),
            self_type: None,
            local_module_depth: self.local_module_depth + 1,
        };
        for item in items {
            nested.visit_item(item);
        }
        self.references.extend(nested.references);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        visit::visit_local(self, local);
        self.bind(&local.pat);
    }

    fn visit_expr_path(&mut self, expression: &'ast syn::ExprPath) {
        if expression.qself.is_none() && expression.path.leading_colon.is_none() {
            self.path(
                expression
                    .path
                    .segments
                    .iter()
                    .map(|part| part.ident.unraw().to_string())
                    .collect(),
            );
        }
        visit::visit_expr_path(self, expression);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if let Expr::Path(receiver) = call.receiver.as_ref()
            && receiver.path.is_ident("self")
            && let Some(ty) = self.self_type
        {
            self.references.push(Reference {
                path: [ty, &[call.method.unraw().to_string()]].concat(),
            });
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_closure(&mut self, expression: &'ast syn::ExprClosure) {
        self.scope(|this| {
            for argument in &expression.inputs {
                this.bind(argument);
            }
            this.visit_expr(&expression.body);
        });
    }

    fn visit_expr_if(&mut self, expression: &'ast syn::ExprIf) {
        self.scope(|this| {
            this.condition(&expression.cond);
            this.visit_block(&expression.then_branch);
        });
        if let Some((_, alternative)) = &expression.else_branch {
            self.visit_expr(alternative);
        }
    }

    fn visit_expr_while(&mut self, expression: &'ast syn::ExprWhile) {
        self.scope(|this| {
            this.condition(&expression.cond);
            this.visit_block(&expression.body);
        });
    }

    fn visit_expr_for_loop(&mut self, expression: &'ast syn::ExprForLoop) {
        self.visit_expr(&expression.expr);
        self.scope(|this| {
            this.bind(&expression.pat);
            this.visit_block(&expression.body);
        });
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.scope(|this| {
            this.bind(&arm.pat);
            if let Some((_, guard)) = &arm.guard {
                this.condition(guard);
            }
            this.visit_expr(&arm.body);
        });
    }
}
