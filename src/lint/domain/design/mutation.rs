//! Follow writes to `self` along each path to a later error return.
//!
//! An error branch that writes the same place again rolls the change back. A
//! write inside that branch records the failure. Neither is reported.
use super::{production, transitions::call_arg, type_arg, type_name};
use crate::lint::{compound_assignment, development_expr, domain::Names, pattern_names, unparen};
use std::collections::BTreeMap;
use syn::{
    Block, Expr, Macro, Member, Pat, Stmt,
    visit::{self, Visit},
};

#[derive(Clone)]
struct Write<'a> {
    /// The fields from `self`, without indexes.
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
    /// Locals that mutably borrow part of `self`, with the place they borrow.
    borrows: BTreeMap<String, Vec<String>>,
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

/// A place inside a value, and whether the expression borrows it mutably.
struct Reached {
    place: Vec<String>,
    borrowed: bool,
}

/// Follow fields, indexes, lookups such as `get_mut` and lock guards.
fn reach(expr: &Expr) -> Option<Reached> {
    let part = |expr| {
        reach(expr).map(|reached| Reached {
            borrowed: false,
            ..reached
        })
    };
    match unparen(expr) {
        Expr::Path(p) => Some(Reached {
            place: vec![p.path.get_ident()?.to_string()],
            borrowed: true,
        }),
        Expr::Field(f) => {
            let mut reached = part(&f.base)?;
            reached.place.push(match &f.member {
                Member::Named(name) => name.to_string(),
                Member::Unnamed(index) => index.index.to_string(),
            });
            Some(reached)
        }
        Expr::Index(i) => part(&i.expr),
        Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => part(&u.expr),
        Expr::Reference(r) => reach(&r.expr).map(|reached| Reached {
            borrowed: r.mutability.is_some(),
            ..reached
        }),
        Expr::Try(t) => reach(&t.expr),
        Expr::Await(a) => reach(&a.base),
        Expr::MethodCall(call) => match call.method.to_string().as_str() {
            "get_mut" | "iter_mut" | "values_mut" | "last_mut" | "first_mut" | "front_mut"
            | "back_mut" | "peek_mut" | "as_mut" | "as_mut_slice" | "deref_mut" | "entry" => {
                reach(&call.receiver).map(|reached| Reached {
                    borrowed: true,
                    ..reached
                })
            }
            // Guards of a Mutex, RwLock or RefCell. An I/O write takes arguments.
            "lock" | "write" | "borrow_mut" if call.args.is_empty() => {
                reach(&call.receiver).map(|reached| Reached {
                    borrowed: true,
                    ..reached
                })
            }
            "ok" | "ok_or" | "ok_or_else" | "unwrap" | "unwrap_or_else" | "expect" | "map_err"
            | "context" | "with_context" | "find" | "filter" | "rev" | "enumerate" | "skip"
            | "flatten" | "next" | "nth" | "and_modify" | "or_insert" | "or_insert_with"
            | "or_default" => {
                // These pass a borrow on. On self they can be methods of the type.
                reach(&call.receiver).filter(|reached| {
                    reached.borrowed
                        && !matches!(unparen(&call.receiver), Expr::Path(p) if p.path.is_ident("self"))
                })
            }
            _ => None,
        },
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
        "Cell" => matches!(method, "set" | "replace"),
        "Vec" | "VecDeque" | "LinkedList" | "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet"
        | "BinaryHeap" | "String" | "IndexMap" | "IndexSet" => matches!(
            method,
            "push"
                | "push_back"
                | "push_front"
                | "push_str"
                | "insert"
                | "extend"
                | "extend_from_slice"
                | "append"
                | "remove"
                | "remove_entry"
                | "split_off"
                | "resize"
                | "resize_with"
                | "insert_str"
                | "swap"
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
                | "retain_mut"
        ),
        _ => false,
    }
}

impl<'a> Flow<'a> {
    fn new(names: &'a Names, owner: Option<&'a str>) -> Self {
        Self {
            names,
            owner,
            borrows: BTreeMap::new(),
            writes: Vec::new(),
            live: true,
            branch: None,
            exits: Vec::new(),
            found: None,
            wrote: false,
        }
    }

    /// The place inside `self` that this expression reaches.
    fn place(&self, expr: &Expr) -> Option<Reached> {
        let mut reached = reach(expr)?;
        let root = reached.place[0].as_str();
        if root != "self" {
            let fields = reached.place.split_off(1);
            reached.place = self.borrows.get(&reached.place[0])?.clone();
            reached.place.extend(fields);
        }
        Some(reached)
    }

    fn bind(&mut self, pattern: &Pat, value: Option<&Expr>) {
        for name in pattern_names(pattern) {
            self.borrows.remove(&name);
        }
        if let Some(reached) = value.and_then(|v| self.place(v)) {
            self.borrow(pattern, &reached);
        }
    }

    /// Remember the names that borrow from the place a pattern matches.
    fn borrow(&mut self, pattern: &Pat, from: &Reached) {
        match pattern {
            Pat::Struct(p) => {
                for field in &p.fields {
                    let mut place = from.place.clone();
                    place.push(match &field.member {
                        Member::Named(name) => name.to_string(),
                        Member::Unnamed(index) => index.index.to_string(),
                    });
                    let from = Reached { place, ..*from };
                    self.borrow(&field.pat, &from);
                }
            }
            Pat::Ident(p) => {
                if from.borrowed || p.by_ref.is_some() && p.mutability.is_some() {
                    self.borrows.insert(p.ident.to_string(), from.place.clone());
                }
            }
            Pat::TupleStruct(p) => p.elems.iter().for_each(|p| self.borrow(p, from)),
            Pat::Tuple(p) => p.elems.iter().for_each(|p| self.borrow(p, from)),
            Pat::Slice(p) => p.elems.iter().for_each(|p| self.borrow(p, from)),
            Pat::Or(p) => p.cases.iter().for_each(|p| self.borrow(p, from)),
            Pat::Paren(p) => self.borrow(&p.pat, from),
            Pat::Type(p) => self.borrow(&p.pat, from),
            _ => {}
        }
    }

    /// The type at a place, or `None` if its declaration is unknown.
    fn type_at(&self, place: &[String]) -> Option<&str> {
        let mut ty = self.owner?;
        for field in &place[1..] {
            ty = self.names.field(ty, field)?;
        }
        Some(ty)
    }

    /// Whether this method call changes the value it is called on.
    fn changes(&self, call: &'a syn::ExprMethodCall) -> bool {
        let Some(reached) = self.place(&call.receiver) else {
            return false;
        };
        let method = call.method.to_string();
        if let Some(ty) = self.type_at(&reached.place)
            && (reached.place.len() > 1 && mutates(ty, &method)
                || self
                    .names
                    .mutators
                    .contains(&(ty.to_owned(), method.clone())))
        {
            return true;
        }
        // A closure that receives the borrow can write through it.
        reached.borrowed
            && matches!(method.as_str(), "for_each" | "map" | "and_modify")
            && matches!(call.args.first(), Some(Expr::Closure(closure)) if {
                let mut flow = self.nested();
                for input in &closure.inputs {
                    flow.bind(input, Some(&call.receiver));
                }
                flow.expr(&closure.body, false);
                flow.wrote
            })
    }

    /// Whether this is `Self::method(self)` for a method that writes to `self`.
    fn qualified(&self, call: &syn::ExprCall) -> bool {
        if let Expr::Path(callee) = unparen(&call.func)
            && let Some(Expr::Path(receiver)) = call.args.first().map(unparen)
            && receiver.path.is_ident("self")
            && let [.., owner, method] = &callee.path.segments.iter().collect::<Vec<_>>()[..]
            && let Some(own) = self.owner
        {
            (owner.ident == "Self" || owner.ident == own)
                && self
                    .names
                    .mutators
                    .contains(&(own.to_owned(), method.ident.to_string()))
        } else {
            false
        }
    }

    /// Follow a closure separately, with the same borrows.
    fn nested(&self) -> Self {
        Self {
            borrows: self.borrows.clone(),
            ..Self::new(self.names, self.owner)
        }
    }

    fn write(&mut self, target: &Expr, expr: &'a Expr) {
        if let Some(Reached { place, .. }) = self.place(target)
            // Assigning to the local itself only replaces the borrow.
            && !matches!(unparen(target), Expr::Path(p) if !p.path.is_ident("self"))
        {
            self.record(place, expr);
        }
    }

    fn record(&mut self, place: Vec<String>, expr: &'a Expr) {
        self.wrote = true;
        self.writes.push(Write { place, expr });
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
                    let mut flow = self.nested();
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
                    // A bound entry is usually filled next. This one is complete.
                    if semi.is_some()
                        && let Expr::MethodCall(call) = expr
                        && (call.method == "or_insert" || call.method == "or_insert_with")
                        && self.live
                        && let Some(reached) = self.place(&call.receiver)
                    {
                        self.record(reached.place, expr);
                    }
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
                if self.changes(call)
                    && let Some(reached) = self.place(&call.receiver)
                {
                    self.record(reached.place, expr);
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
                if self.qualified(call) {
                    self.record(vec!["self".into()], expr);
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

/// The type name used to look up fields, seen through a reference, a smart
/// pointer or a lock.
pub(in crate::lint::domain) fn field_type(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Reference(r) => field_type(&r.elem),
        syn::Type::Path(path) => {
            let part = path.path.segments.last()?;
            if ["Box", "Arc", "Rc", "Mutex", "RwLock", "RefCell"]
                .iter()
                .any(|name| part.ident == name)
            {
                return field_type(type_arg(part, 0)?);
            }
            type_name(ty)
        }
        _ => None,
    }
}
