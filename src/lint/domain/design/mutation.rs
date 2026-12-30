//! Follow writes to `self` along each path to a later error return.
//!
//! An error branch that writes the same place again rolls the change back. A
//! write inside that branch records the failure. Neither is reported.
use super::{production, transitions::call_arg, type_arg, type_name};
use crate::lint::{compound_assignment, development_expr, domain::Names, pattern_names, unparen};
use std::collections::BTreeSet;
use syn::{
    Block, Expr, Macro, Member, Pat, Stmt,
    visit::{self, Visit},
};

#[derive(Clone)]
struct Write<'a> {
    /// The fields from `self` or a local borrow, without indexes.
    place: Vec<String>,
    expr: &'a Expr,
}

/// Where a conditional branch starts in the list of writes.
#[derive(Clone, Copy)]
struct Branch {
    /// Writes before the condition ran.
    before: usize,
    /// Writes before the branch body ran.
    body: usize,
}

struct Flow<'a> {
    names: &'a Names,
    owner: Option<&'a str>,
    /// Locals that mutably borrow part of `self`.
    borrows: BTreeSet<String>,
    writes: Vec<Write<'a>>,
    live: bool,
    branch: Option<Branch>,
    /// Writes carried out of the innermost loop by `break` or `continue`.
    exits: Vec<Write<'a>>,
    found: Option<&'a Expr>,
    /// Whether any path writes to `self`.
    wrote: bool,
}

/// List the methods in this file that write to `self`.
pub(in crate::lint::domain) fn mutators(file: &syn::File, names: &Names) -> Vec<(String, String)> {
    struct Methods<'n> {
        names: &'n Names,
        found: Vec<(String, String)>,
    }
    impl<'ast> Visit<'ast> for Methods<'_> {
        fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
            if production(&item.attrs) {
                visit::visit_item_mod(self, item);
            }
        }
        fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
            let Some(owner) = type_name(&item.self_ty).filter(|_| production(&item.attrs)) else {
                return;
            };
            for member in &item.items {
                let syn::ImplItem::Fn(f) = member else {
                    continue;
                };
                let key = (owner.clone(), f.sig.ident.to_string());
                if production(&f.attrs)
                    && f.sig
                        .receiver()
                        .is_some_and(|r| r.reference.is_some() && r.mutability.is_some())
                    && !self.names.mutators.contains(&key)
                {
                    let mut flow = Flow::new(self.names, Some(&owner));
                    flow.block(&f.block, false);
                    if flow.wrote {
                        self.found.push(key);
                    }
                }
            }
        }
    }
    let mut methods = Methods {
        names,
        found: Vec::new(),
    };
    methods.visit_file(file);
    methods.found
}

/// Return the first write that can remain after this body returns an error.
pub(super) fn before_failure<'a>(
    body: &'a Block,
    names: &'a Names,
    owner: Option<&'a str>,
) -> Option<&'a Expr> {
    let mut flow = Flow::new(names, owner);
    flow.block(body, true);
    flow.found
}

fn place(expr: &Expr) -> Option<Vec<String>> {
    match unparen(expr) {
        Expr::Path(p) => Some(vec![p.path.get_ident()?.to_string()]),
        Expr::Field(f) => {
            let mut place = place(&f.base)?;
            place.push(match &f.member {
                Member::Named(name) => name.to_string(),
                Member::Unnamed(index) => index.index.to_string(),
            });
            Some(place)
        }
        Expr::Index(i) => place(&i.expr),
        Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => place(&u.expr),
        _ => None,
    }
}

fn add<'a>(writes: &mut Vec<Write<'a>>, more: &[Write<'a>]) {
    for write in more {
        // One call to mem::swap writes to two places.
        if !writes
            .iter()
            .any(|w| std::ptr::eq(w.expr, write.expr) && w.place == write.place)
        {
            writes.push(write.clone());
        }
    }
}

/// The first write that no later write to the same place undoes.
fn remaining<'a>(writes: &[Write<'a>], undone: &[Write<'a>]) -> Option<&'a Expr> {
    writes
        .iter()
        .find(|w| !undone.iter().any(|u| w.place.starts_with(&u.place)))
        .map(|w| w.expr)
}

/// Whether a standard collection or `Option` of this type changes in `method`.
fn mutates(ty: &str, method: &str) -> bool {
    match ty {
        // take() usually moves the value into the operation that can fail.
        "Option" => matches!(method, "replace" | "insert"),
        "Vec" | "VecDeque" | "LinkedList" | "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet"
        | "BinaryHeap" | "String" | "IndexMap" | "IndexSet" => matches!(
            method,
            "push"
                | "push_back"
                | "push_front"
                | "push_str"
                | "insert"
                | "extend"
                | "append"
                | "remove"
                | "swap_remove"
                | "pop"
                | "pop_back"
                | "pop_front"
                | "pop_first"
                | "pop_last"
                | "clear"
                | "truncate"
                | "drain"
                | "retain"
        ),
        _ => false,
    }
}

impl<'a> Flow<'a> {
    fn new(names: &'a Names, owner: Option<&'a str>) -> Self {
        Self {
            names,
            owner,
            borrows: BTreeSet::new(),
            writes: Vec::new(),
            live: true,
            branch: None,
            exits: Vec::new(),
            found: None,
            wrote: false,
        }
    }

    /// Whether this calls a method on `self` that writes to it.
    fn delegates(&self, call: &syn::ExprMethodCall) -> bool {
        matches!(unparen(&call.receiver), Expr::Path(p) if p.path.is_ident("self"))
            && self.owner.is_some_and(|owner| {
                self.names
                    .mutators
                    .contains(&(owner.to_owned(), call.method.to_string()))
            })
    }

    fn own(&self, place: &[String]) -> bool {
        place[0] == "self" || self.borrows.contains(&place[0])
    }

    /// Whether the value is a mutable borrow of part of `self`.
    fn borrowed(&self, expr: &Expr) -> bool {
        match unparen(expr) {
            Expr::Reference(r) => {
                r.mutability.is_some() && place(&r.expr).is_some_and(|p| self.own(&p))
            }
            Expr::Try(t) => self.borrowed(&t.expr),
            Expr::MethodCall(call) => match call.method.to_string().as_str() {
                "get_mut" | "iter_mut" | "values_mut" | "last_mut" | "first_mut" | "front_mut"
                | "back_mut" | "as_mut" => place(&call.receiver).is_some_and(|p| self.own(&p)),
                "ok_or" | "ok_or_else" | "unwrap" | "expect" | "find" | "filter" | "rev"
                | "enumerate" => self.borrowed(&call.receiver),
                _ => false,
            },
            _ => false,
        }
    }

    fn bind(&mut self, pattern: &Pat, value: Option<&Expr>) {
        let borrowed = value.is_some_and(|v| self.borrowed(v));
        for name in pattern_names(pattern) {
            if borrowed {
                self.borrows.insert(name);
            } else {
                self.borrows.remove(&name);
            }
        }
    }

    fn collection(&self, place: &[String]) -> Option<&str> {
        let [root, fields @ ..] = place else {
            return None;
        };
        if root != "self" || fields.is_empty() {
            return None;
        }
        let mut ty = self.owner?;
        for field in fields {
            ty = self.names.field(ty, field)?;
        }
        Some(ty)
    }

    fn write(&mut self, target: &Expr, expr: &'a Expr) {
        if let Some(place) = place(target)
            && self.own(&place)
            // Assigning to the local itself only replaces the borrow.
            && (place.len() > 1
                || place[0] == "self"
                || matches!(unparen(target), Expr::Unary(_) | Expr::Index(_)))
        {
            self.wrote = true;
            self.writes.push(Write { place, expr });
        }
    }

    /// An error can return here, after the first `count` writes.
    fn may_fail(&mut self, count: usize, handled: &[Write<'a>]) {
        if self.live && self.found.is_none() {
            self.found = remaining(&self.writes[..count], handled);
        }
    }

    /// Writes in the error handlers of a call chain, such as `.map_err(|e| ..)`.
    fn handlers(&self, expr: &'a Expr) -> Vec<Write<'a>> {
        match unparen(expr) {
            Expr::Try(e) => self.handlers(&e.expr),
            Expr::Await(e) => self.handlers(&e.base),
            Expr::MethodCall(call) => {
                let mut writes = self.handlers(&call.receiver);
                if (call.method == "map_err"
                    || call.method == "inspect_err"
                    || call.method == "or_else")
                    && let Some(Expr::Closure(closure)) = call.args.first()
                {
                    let mut flow = Flow::new(self.names, self.owner);
                    flow.expr(&closure.body, false);
                    writes.append(&mut flow.writes);
                }
                writes
            }
            _ => Vec::new(),
        }
    }

    /// This path always returns an error.
    fn fails(&mut self) {
        if self.live && self.found.is_none() {
            let len = self.writes.len();
            let branch = self.branch.unwrap_or(Branch {
                before: len,
                body: len,
            });
            self.found = remaining(&self.writes[..branch.before], &self.writes[branch.body..]);
        }
        self.live = false;
    }

    /// Run one alternative from the current state and collect where it ends.
    fn alternative(
        &mut self,
        before: usize,
        joined: &mut Option<Vec<Write<'a>>>,
        run: impl FnOnce(&mut Self),
    ) {
        let entry = self.writes.clone();
        let borrows = self.borrows.clone();
        let body = entry.len();
        let outer = self.branch.replace(Branch { before, body });
        run(self);
        self.branch = outer;
        self.borrows = borrows;
        let end = std::mem::replace(&mut self.writes, entry);
        if self.live {
            // Every alternative extends the same list.
            match joined {
                Some(writes) => add(writes, &end[body..]),
                None => *joined = Some(end),
            }
        }
        self.live = true;
    }

    fn join(&mut self, joined: Option<Vec<Write<'a>>>) {
        self.live = joined.is_some();
        self.writes = joined.unwrap_or_default();
    }

    /// Run the body twice so a write in one iteration meets an error in the next.
    fn repeat(&mut self, mut body: impl FnMut(&mut Self)) {
        let outer = std::mem::take(&mut self.exits);
        let borrows = self.borrows.clone();
        for _ in 0..2 {
            let entry = self.writes.clone();
            body(self);
            if !self.live {
                self.writes = entry;
            }
            self.live = true;
            let exits = std::mem::take(&mut self.exits);
            add(&mut self.writes, &exits);
        }
        self.borrows = borrows;
        self.exits = outer;
    }

    fn block(&mut self, block: &'a Block, tail: bool) {
        let borrows = self.borrows.clone();
        for (i, stmt) in block.stmts.iter().enumerate() {
            if !self.live || self.found.is_some() {
                break;
            }
            match stmt {
                Stmt::Local(local) if production(&local.attrs) => {
                    let before = self.writes.len();
                    let init = local.init.as_ref();
                    if let Some(init) = init {
                        self.expr(&init.expr, false);
                        if let Some((_, diverge)) = &init.diverge
                            && self.live
                        {
                            self.alternative(before, &mut None, |flow| flow.expr(diverge, false));
                        }
                    }
                    self.bind(&local.pat, init.map(|i| &*i.expr));
                }
                Stmt::Expr(expr, semi) => {
                    let last = i + 1 == block.stmts.len();
                    self.expr(expr, tail && last && semi.is_none());
                }
                Stmt::Macro(m) if production(&m.attrs) => self.invocation(&m.mac),
                _ => {}
            }
        }
        self.borrows = borrows;
    }

    fn condition(&mut self, expr: &'a Expr) {
        match unparen(expr) {
            Expr::Let(e) => {
                self.expr(&e.expr, false);
                self.bind(&e.pat, Some(&e.expr));
            }
            Expr::Binary(e) if matches!(e.op, syn::BinOp::And(_)) => {
                self.condition(&e.left);
                self.condition(&e.right);
            }
            _ => self.expr(expr, false),
        }
    }

    fn invocation(&mut self, mac: &Macro) {
        let Some(name) = mac.path.segments.last() else {
            return;
        };
        match name.ident.to_string().as_str() {
            "bail" => self.fails(),
            "ensure" => self.may_fail(self.writes.len(), &[]),
            "panic" | "unreachable" | "todo" | "unimplemented" => self.live = false,
            _ => {}
        }
    }

    /// Visit in evaluation order. The value of a `tail` expression is returned.
    fn expr(&mut self, expr: &'a Expr, tail: bool) {
        if !self.live || self.found.is_some() || development_expr(expr) {
            return;
        }
        let before = self.writes.len();
        let handled = match expr {
            Expr::Try(_) => self.handlers(expr),
            Expr::MethodCall(_) | Expr::Await(_) if tail => self.handlers(expr),
            _ => Vec::new(),
        };
        match expr {
            Expr::Paren(e) => self.expr(&e.expr, tail),
            Expr::Group(e) => self.expr(&e.expr, tail),
            Expr::Block(e) => self.block(&e.block, tail),
            Expr::Unsafe(e) => self.block(&e.block, tail),
            Expr::Assign(e) => {
                self.expr(&e.right, false);
                self.write(&e.left, expr);
            }
            Expr::Binary(e) if compound_assignment(&e.op) => {
                self.expr(&e.right, false);
                self.write(&e.left, expr);
            }
            Expr::MethodCall(call) => {
                visit::visit_expr(self, expr);
                let method = call.method.to_string();
                if place(&call.receiver)
                    .and_then(|p| self.collection(&p).map(|ty| mutates(ty, &method)))
                    == Some(true)
                    || self.delegates(call)
                {
                    self.write(&call.receiver, expr);
                }
                // A failed lookup such as remove().ok_or(..) wrote nothing.
                if tail {
                    self.may_fail(before, &handled);
                }
            }
            Expr::Try(e) => {
                self.expr(&e.expr, false);
                self.may_fail(before, &handled);
            }
            Expr::Await(e) => {
                self.expr(&e.base, false);
                if tail {
                    self.may_fail(before, &handled);
                }
            }
            Expr::Call(call) => {
                visit::visit_expr(self, expr);
                // These leave another value behind. Only swap writes to its second argument.
                if let Expr::Path(callee) = &*call.func
                    && let [.., module, name] = &callee.path.segments.iter().collect::<Vec<_>>()[..]
                    && module.ident == "mem"
                {
                    let targets = match name.ident.to_string().as_str() {
                        "take" | "replace" => 1,
                        "swap" => 2,
                        _ => 0,
                    };
                    for arg in call.args.iter().take(targets) {
                        if let Expr::Reference(target) = arg {
                            self.write(&target.expr, expr);
                        }
                    }
                }
                if tail && call_arg(expr, "Err").is_some() {
                    self.fails();
                } else if tail && call_arg(expr, "Ok").is_none() && !call.args.is_empty() {
                    self.may_fail(before, &handled);
                }
            }
            Expr::Return(e) => {
                if let Some(value) = &e.expr {
                    self.expr(value, true);
                }
                self.live = false;
            }
            Expr::Break(_) | Expr::Continue(_) => {
                visit::visit_expr(self, expr);
                let writes = std::mem::take(&mut self.writes);
                add(&mut self.exits, &writes);
                self.writes = writes;
                self.live = false;
            }
            Expr::If(e) => {
                let borrows = self.borrows.clone();
                self.condition(&e.cond);
                if !self.live {
                    return;
                }
                let mut joined = None;
                self.alternative(before, &mut joined, |flow| flow.block(&e.then_branch, tail));
                self.borrows = borrows;
                self.alternative(before, &mut joined, |flow| {
                    if let Some((_, otherwise)) = &e.else_branch {
                        flow.expr(otherwise, tail);
                    }
                });
                self.join(joined);
            }
            Expr::Match(e) => {
                self.expr(&e.expr, false);
                if !self.live {
                    return;
                }
                let mut joined = None;
                for arm in e.arms.iter().filter(|arm| production(&arm.attrs)) {
                    self.alternative(before, &mut joined, |flow| {
                        flow.bind(&arm.pat, Some(&e.expr));
                        if let Some((_, guard)) = &arm.guard {
                            flow.expr(guard, false);
                        }
                        flow.expr(&arm.body, tail);
                    });
                }
                self.join(joined);
            }
            Expr::ForLoop(e) => {
                self.expr(&e.expr, false);
                self.repeat(|flow| {
                    flow.bind(&e.pat, Some(&e.expr));
                    flow.block(&e.body, false);
                });
            }
            Expr::While(e) => self.repeat(|flow| {
                flow.condition(&e.cond);
                flow.block(&e.body, false);
            }),
            Expr::Loop(e) => self.repeat(|flow| flow.block(&e.body, false)),
            Expr::Macro(e) => self.invocation(&e.mac),
            // These have a separate return or question-mark boundary.
            Expr::Closure(_) | Expr::Async(_) | Expr::TryBlock(_) | Expr::Const(_) => {}
            _ => visit::visit_expr(self, expr),
        }
    }
}

impl<'a> Visit<'a> for Flow<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        self.expr(expr, false);
    }
    fn visit_item(&mut self, _: &'a syn::Item) {}
}

/// The type name used to look up fields, seen through a box or a reference.
pub(in crate::lint::domain) fn field_type(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Reference(r) => field_type(&r.elem),
        syn::Type::Path(path) => {
            let part = path.path.segments.last()?;
            if part.ident == "Box" {
                return field_type(type_arg(part, 0)?);
            }
            type_name(ty)
        }
        _ => None,
    }
}
