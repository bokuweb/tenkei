use std::collections::{BTreeSet, VecDeque};
use syn::{Item, UseTree, Visibility};

mod types;
pub(super) use types::{CallArgument, CallSite, Record};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Type,
    Function,
}

#[derive(Clone)]
pub(super) struct Scope<'a> {
    root: &'a [Item],
    pub items: &'a [Item],
    pub public: bool,
    path: Vec<String>,
}

impl<'a> Scope<'a> {
    pub fn find(mut items: &'a [Item], path: &str) -> Option<Self> {
        let root = items;
        let mut public = true;
        let mut parents = Vec::new();
        for name in path.split("::").filter(|name| !name.is_empty()) {
            let module = items.iter().find_map(|item| match item {
                Item::Mod(m) if m.ident == name => Some(m),
                _ => None,
            })?;
            parents.push(module.ident.to_string());
            public &= matches!(module.vis, Visibility::Public(_));
            items = &module.content.as_ref()?.1;
        }
        Some(Self {
            root,
            items,
            public,
            path: parents,
        })
    }

    pub fn function(root: &'a [Item], path: &str) -> Option<String> {
        let parts = path.split("::").map(str::to_owned).collect::<Vec<_>>();
        Self::find(root, "")?
            .resolve(&parts, &mut Search::new(), Kind::Function, true)
            .ok()
            .flatten()
    }

    pub fn public_path(root: &'a [Item], ty: &str) -> Option<String> {
        let mut queue = VecDeque::from([(String::new(), String::new())]);
        let mut visited = BTreeSet::new();
        while let Some((module, prefix)) = queue.pop_front() {
            if !visited.insert(module.clone()) {
                continue;
            }
            let scope = Self::find(root, &module)?;
            for name in scope.export_names() {
                let Ok(Some(target)) = scope.lookup(&name, &mut Search::new(), true, Kind::Type)
                else {
                    continue;
                };
                let path = format!("{prefix}{name}");
                if ty.split_once('<').is_some_and(|(base, _)| target == base)
                    || scope
                        .expand(target.clone(), vec![], &mut Search::new())
                        .as_deref()
                        == Some(ty)
                {
                    return Some(path);
                }
                if Self::find(root, &target).is_some() {
                    queue.push_back((target, format!("{path}::")));
                }
            }
        }
        None
    }

    fn export_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut pending = vec![self.path.join("::")];
        while let Some(module) = pending.pop() {
            if !visited.insert(module.clone()) {
                continue;
            }
            let Some(scope) = Self::find(self.root, &module) else {
                continue;
            };
            for item in scope.items {
                match item {
                    Item::Mod(m) if matches!(m.vis, Visibility::Public(_)) => {
                        names.insert(m.ident.to_string());
                    }
                    Item::Struct(s) if matches!(s.vis, Visibility::Public(_)) => {
                        names.insert(s.ident.to_string());
                    }
                    Item::Type(t) if matches!(t.vis, Visibility::Public(_)) => {
                        names.insert(t.ident.to_string());
                    }
                    Item::Use(u)
                        if matches!(u.vis, Visibility::Public(_)) && u.leading_colon.is_none() =>
                    {
                        imports(&u.tree, &mut Vec::new(), &mut |name, parts| {
                            if let Some(name) = name {
                                names.insert(name.to_owned());
                            } else if let Ok(Some(target)) =
                                scope.resolve(parts, &mut Search::new(), Kind::Type, false)
                            {
                                pending.push(target);
                            }
                        });
                    }
                    _ => {}
                }
            }
        }
        names
    }

    fn resolve(
        &self,
        parts: &[String],
        search: &mut Search,
        kind: Kind,
        exported: bool,
    ) -> Result<Option<String>, ()> {
        let mut scope = self.path.clone();
        let mut parts = parts.iter().peekable();
        while let Some(part) = parts.peek() {
            match part.as_str() {
                "crate" => scope.clear(),
                "super" => {
                    scope.pop().ok_or(())?;
                }
                "self" => {}
                _ => break,
            }
            parts.next();
        }
        let mut module = scope.join("::");
        while let Some(part) = parts.next() {
            let kind = if parts.peek().is_some() {
                Kind::Type
            } else {
                kind
            };
            let Some(scope) = Self::find(self.root, &module) else {
                return Ok(None);
            };
            let Some(target) = scope.lookup(part, search, exported, kind)? else {
                return Ok(None);
            };
            module = target;
        }
        Ok(Some(module))
    }

    fn lookup(
        &self,
        name: &str,
        search: &mut Search,
        exported: bool,
        kind: Kind,
    ) -> Result<Option<String>, ()> {
        let key = self
            .path
            .iter()
            .map(String::as_str)
            .chain([name])
            .collect::<Vec<_>>()
            .join("::");
        let query = (kind, key.clone());
        if search.active.contains(&query) {
            return Ok(None);
        }
        search.remaining = search.remaining.checked_sub(1).ok_or(())?;
        if search.active.len() >= 128 {
            return Err(());
        }
        search.active.insert(query.clone());
        let result = self.binding(name, key, search, exported, kind);
        search.active.remove(&query);
        result
    }

    fn binding(
        &self,
        name: &str,
        key: String,
        search: &mut Search,
        exported: bool,
        kind: Kind,
    ) -> Result<Option<String>, ()> {
        let mut named = None;
        let mut globs = Vec::new();
        for item in self.items {
            match (kind, item) {
                (Kind::Function, Item::Fn(f)) if f.sig.ident == name => {
                    return Ok((!exported || matches!(f.vis, Visibility::Public(_))).then_some(key));
                }
                (Kind::Type, Item::Mod(m)) if m.ident == name => {
                    return Ok((!exported || matches!(m.vis, Visibility::Public(_))).then_some(key));
                }
                (Kind::Type, Item::Struct(s)) if s.ident == name => {
                    return Ok((!exported || matches!(s.vis, Visibility::Public(_))).then_some(key));
                }
                (Kind::Type, Item::Trait(t)) if t.ident == name => {
                    return Ok((!exported || matches!(t.vis, Visibility::Public(_))).then_some(key));
                }
                (Kind::Type, Item::Type(t)) if t.ident == name => {
                    return Ok((!exported || matches!(t.vis, Visibility::Public(_))).then_some(key));
                }
                (Kind::Type, Item::Enum(e)) if e.ident == name => return Err(()),
                (Kind::Type, Item::Union(u)) if u.ident == name => return Err(()),
                (_, Item::Use(u))
                    if u.leading_colon.is_none()
                        && !u.attrs.iter().any(|a| a.path().is_ident("prelude_import")) =>
                {
                    let visible = !exported || matches!(u.vis, Visibility::Public(_));
                    imports(&u.tree, &mut Vec::new(), &mut |alias, parts| match alias {
                        Some(alias) if alias == name => {
                            let paths = named.get_or_insert_with(Vec::new);
                            if visible {
                                paths.push(parts.to_vec());
                            }
                        }
                        None if visible => globs.push(parts.to_vec()),
                        _ => {}
                    });
                }
                _ => {}
            }
        }
        let mut found = None;
        let glob = named.is_none();
        for path in named.unwrap_or(globs) {
            let Some(mut target) =
                self.resolve(&path, search, if glob { Kind::Type } else { kind }, false)?
            else {
                continue;
            };
            if glob {
                let Some(scope) = Self::find(self.root, &target) else {
                    continue;
                };
                let Some(item) = scope.lookup(name, search, exported, kind)? else {
                    continue;
                };
                target = item;
            }

            if found.as_ref().is_some_and(|previous| previous != &target) {
                return Err(());
            }
            found = Some(target);
        }
        Ok(found)
    }
}

struct Search {
    obligations: Vec<types::Projection>,
    active: BTreeSet<(Kind, String)>,
    depth: usize,
    remaining: usize,
}

impl Search {
    fn new() -> Self {
        Self {
            obligations: Vec::new(),
            active: BTreeSet::new(),
            depth: 0,
            remaining: 4096,
        }
    }
}

fn imports(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    visit: &mut impl FnMut(Option<&str>, &[String]),
) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            imports(&path.tree, prefix, visit);
            prefix.pop();
        }
        UseTree::Group(group) => {
            for item in &group.items {
                imports(item, prefix, visit);
            }
        }
        UseTree::Glob(_) => visit(None, prefix),
        UseTree::Name(item) if item.ident == "self" => {
            if let Some(name) = prefix.last() {
                visit(Some(name), prefix);
            }
        }
        UseTree::Rename(item) if item.rename == "_" => {}
        UseTree::Rename(item) if item.ident == "self" => {
            visit(Some(&item.rename.to_string()), prefix)
        }
        UseTree::Name(item) => {
            let name = item.ident.to_string();
            prefix.push(name.clone());
            visit(Some(&name), prefix);
            prefix.pop();
        }
        UseTree::Rename(item) => {
            prefix.push(item.ident.to_string());
            visit(Some(&item.rename.to_string()), prefix);
            prefix.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualify_local_parent_and_grouped_imports() -> syn::Result<()> {
        let source = syn::parse_file(
            "struct Stock;
            mod items { pub struct Stock; }
            pub mod shop {
                struct Stock;
                mod rules { pub trait Check {} pub trait Book {} }
                pub mod orders {
                    pub struct Cart;
                    use crate::items::{self, Stock as Units};
                    use super::rules::{self as policy, Check};
                }
            }",
        )?;
        let scope = Scope::find(&source.items, "shop::orders").unwrap();
        assert!(scope.public);
        for (path, expected) in [
            ("Cart", "shop::orders::Cart"),
            ("self::Cart", "shop::orders::Cart"),
            ("super::Stock", "shop::Stock"),
            ("super::super::Stock", "Stock"),
            ("items::Stock", "items::Stock"),
            ("Units", "items::Stock"),
            ("Check", "shop::rules::Check"),
            ("policy::Book", "shop::rules::Book"),
        ] {
            assert_eq!(
                scope.qualify(&syn::parse_str(path)?).as_deref(),
                Some(expected)
            );
        }
        for invalid in [
            "super::super::super::Stock",
            "Stock<u32>",
            "::external::Stock",
        ] {
            assert!(scope.qualify(&syn::parse_str(invalid)?).is_none());
        }
        Ok(())
    }

    #[test]
    fn follow_reexports_and_reject_competing_globs() -> syn::Result<()> {
        let source = syn::parse_file(
            "mod a { pub struct Cart; pub struct Stock; pub trait Book {} }
             mod b { pub struct Cart; pub struct Stock; }
             mod catalog { pub use crate::a::{self as inventory, *}; pub use crate::cycle::*; }
             mod cycle { pub use crate::catalog::*; }
             mod rules {
                 use crate::cycle::*;
                 use crate::a::*;
                 use crate::b::*;
                 use crate::catalog::Stock;
             }",
        )?;
        let scope = Scope::find(&source.items, "rules").unwrap();
        for (path, expected) in [
            ("Cart", None),
            ("Stock", Some("a::Stock")),
            ("Book", Some("a::Book")),
            ("inventory::Cart", Some("a::Cart")),
            ("Missing", None),
        ] {
            assert_eq!(scope.qualify(&syn::parse_str(path)?).as_deref(), expected);
        }
        Ok(())
    }

    #[test]
    fn resolve_aliases_in_their_declaring_module() -> syn::Result<()> {
        let source = syn::parse_file(
            "mod private {
                pub struct Stock { pub count: Qty }
                type Units = u32;
                pub type Qty = Units;
                pub fn count() {}
            }
            mod catalog {
                type Local = super::private::Stock;
                pub type Item = Local;
                pub use super::private::count as Item;
                pub(crate) use super::private::count as hidden;
            }
            pub mod api { pub use super::catalog::*; }
            mod caller { use crate::api::Item as Order; type Local = bool; }",
        )?;
        let root = &source.items;
        let scope = Scope::find(root, "caller").unwrap();
        assert_eq!(
            scope.qualify(&syn::parse_str("Order")?).as_deref(),
            Some("private::Stock")
        );
        assert_eq!(
            scope
                .qualify(&syn::parse_str("crate::private::Qty")?)
                .as_deref(),
            Some("u32")
        );
        assert_eq!(
            Scope::public_path(root, "private::Stock").as_deref(),
            Some("api::Item")
        );
        assert_eq!(
            Scope::function(root, "api::Item").as_deref(),
            Some("private::count")
        );
        for private in [
            "private::count",
            "catalog::Item",
            "api::hidden",
            "api::Local",
        ] {
            assert!(Scope::function(root, private).is_none());
        }
        Ok(())
    }

    #[test]
    fn bind_alias_arguments_at_use_and_associated_types_at_impl() -> syn::Result<()> {
        let source = syn::parse_file(
            "mod model {
                pub trait Supply { type Item; type Owner; }
                pub struct Stock;
                pub struct Store;
                pub type Of<T> = <T as Supply>::Item;
                pub type DefaultItem<T = Store> = Of<T>;
            }
            mod rules {
                use crate::model::{Store as Local, Supply, Stock};
                impl Supply for Local { type Item = Stock; type Owner = Self; }
                impl Supply for Stock { type Item = bool; type Owner = Self; }
            }
            pub use model::Of;
            pub type Inventory = Of<model::Store>;
            mod client {
                use crate::model::{Stock as Store, Supply as Source};
                type Stock = u32;
                type Identity<T> = T;
            }",
        )?;
        let scope = Scope::find(&source.items, "client").unwrap();
        for (ty, expected) in [
            ("crate::Of<Store>", "bool"),
            ("Identity<Stock>", "u32"),
            ("crate::model::DefaultItem", "model::Stock"),
            ("<crate::model::Store as Source>::Item", "model::Stock"),
            ("<Store as Source>::Owner", "model::Stock"),
            ("crate::Of<Identity<crate::model::Store>>", "model::Stock"),
        ] {
            assert_eq!(
                scope.type_name(&syn::parse_str(ty)?).as_deref(),
                Some(expected),
                "{ty}"
            );
        }
        assert_eq!(
            Scope::public_path(&source.items, "model::Stock").as_deref(),
            Some("Inventory")
        );
        Ok(())
    }

    #[test]
    fn specialize_trait_and_associated_arguments_in_separate_scopes() -> syn::Result<()> {
        let source = syn::parse_file(
            "mod warehouse {
                pub trait Supply<const ZONE: usize> { type Item<'a, F>; }
                pub struct Store;
                pub struct Stock;
                pub type OnHand<'a, W, const N: usize = 0> = <W as Supply<N>>::Item<'a, Stock>;
            }
            mod rules {
                use crate::warehouse::{Supply, Store};
                type Stock = bool;
                impl<W> Supply<0> for W { type Item<'a, T> = T; }
                impl Supply<1> for Store { type Item<'a, T> = Stock; }
                impl Supply<2> for Store { type Item<'a, T> = Self; }
            }
            use warehouse::{OnHand, Store, Supply};
            pub type Allocation = OnHand<'static, Store>;",
        )?;
        let scope = Scope::find(&source.items, "").unwrap();
        for (ty, expected) in [
            ("Allocation", "warehouse::Stock"),
            ("OnHand<Store, 0>", "warehouse::Stock"),
            ("OnHand<'static, Store, 1>", "bool"),
            ("OnHand<Store, 0x2>", "warehouse::Store"),
            ("<Store as Supply<0>>::Item<'static, u8>", "u8"),
        ] {
            assert_eq!(
                scope.type_name(&syn::parse_str(ty)?).as_deref(),
                Some(expected),
                "{ty}"
            );
        }
        assert_eq!(
            Scope::public_path(&source.items, "warehouse::Stock").as_deref(),
            Some("Allocation")
        );
        for ty in [
            "OnHand<Store, 3>",
            "OnHand<Store, { 1 + 1 }>",
            "OnHand<Store, Store>",
            "<Store as Supply<0>>::Item",
            "<Store as Supply<0>>::Item<u8, bool>",
            "<Store as Supply<0>>::Item<1>",
            "<Store as Supply>::Item<u8>",
        ] {
            assert!(scope.type_name(&syn::parse_str(ty)?).is_none(), "{ty}");
        }
        Ok(())
    }

    #[test]
    fn require_consistent_impl_parameters_and_unique_matching_heads() -> syn::Result<()> {
        let source = syn::parse_file(
            "trait Map<T, const N: bool> { type Output<const ENABLED: bool>; }
             trait Choose<const B: bool> { type Result; }
             impl<T, const N: bool> Map<T, N> for T {
                 type Output<const ENABLED: bool> = <Self as Choose<ENABLED>>::Result;
             }
             impl<T> Choose<true> for T { type Result = T; }
             impl<T> Choose<false> for T { type Result = u32; }
             impl Choose<true> for u8 { type Result = u8; }",
        )?;
        let scope = Scope::find(&source.items, "").unwrap();
        for (ty, expected) in [
            ("<bool as Map<bool, false>>::Output<true>", Some("bool")),
            ("<bool as Map<bool, true>>::Output<false>", Some("u32")),
            ("<bool as Map<u8, true>>::Output<false>", None),
            ("<u8 as Choose<true>>::Result", None),
        ] {
            assert_eq!(
                scope.type_name(&syn::parse_str(ty)?).as_deref(),
                expected,
                "{ty}"
            );
        }
        Ok(())
    }

    #[test]
    fn check_local_trait_bounds_and_associated_equalities() -> syn::Result<()> {
        let source = syn::parse_file(
            "mod model {
                pub trait Source { type Output; }
                pub trait Registered {}
                pub trait Ready {}
                pub trait Zone<const N: usize> { type Value<T>; }
                pub struct Store;
                pub struct Wrong;
                pub struct Missing;
                impl Registered for Store {}
                impl Registered for Wrong {}
                impl<T: Registered> Ready for T {}
                impl Zone<2> for Store { type Value<T> = T; }
                impl Zone<2> for Missing { type Value<T> = T; }
                impl Zone<2> for Wrong { type Value<T> = bool; }
            }
            mod rules {
                use super::model::{Zone as Storage, Ready, Source};
                type Expected = u8;
                impl<W: Ready> Source for W where W: Storage<2, Value<Expected> = Expected> {
                    type Output = <W as Storage<2>>::Value<Expected>;
                }
            }
            use model::*;
            type Expected = bool;",
        )?;
        let scope = Scope::find(&source.items, "").unwrap();
        for (ty, expected) in [
            ("<Store as Source>::Output", Some("u8")),
            ("<Wrong as Source>::Output", None),
            ("<Missing as Source>::Output", None),
        ] {
            assert_eq!(
                scope.type_name(&syn::parse_str(ty)?).as_deref(),
                expected,
                "{ty}"
            );
        }
        Ok(())
    }

    #[test]
    fn reject_recursive_and_ambiguous_obligations() -> syn::Result<()> {
        for implementations in [
            "impl<W: B> A for W {} impl<W: A> B for W {}",
            "impl A for Store {} impl A for Store {}",
            "impl A for Store {}",
            "impl A for Store {} impl B for Store {} impl B for Store {}",
        ] {
            let source = syn::parse_file(&format!(
                "trait A {{}} trait B {{}} trait Supply {{ type Item; }}
                 struct Store;
                 impl<W: A + B> Supply for W {{ type Item = bool; }}
                 {implementations}"
            ))?;
            let scope = Scope::find(&source.items, "").unwrap();
            assert!(
                scope
                    .type_name(&syn::parse_str("<Store as Supply>::Item")?)
                    .is_none(),
                "{implementations}"
            );
        }
        Ok(())
    }

    #[test]
    fn reject_ambiguous_recursive_and_unbound_projections() -> syn::Result<()> {
        let source = syn::parse_file(
            "trait Supply { type Item; }
             struct A; struct B; struct C;
             impl Supply for A { type Item = bool; }
             impl Supply for A { type Item = u8; }
             impl Supply for B { type Item = <Self as Supply>::Item; }
             impl<T: Bound> Supply for T { type Item = T; }
             type Of<T> = <T as Supply>::Item;
             type Loop<T> = Loop<T>;",
        )?;
        let scope = Scope::find(&source.items, "").unwrap();
        for ty in [
            "Of<A>",
            "Of<B>",
            "Of<C>",
            "Of",
            "Of<1>",
            "Loop<u8>",
            "<A>::Item",
            "<A as Supply>::Item<u8>",
            "<B as Supply>::Missing",
        ] {
            assert!(scope.type_name(&syn::parse_str(ty)?).is_none(), "{ty}");
        }
        Ok(())
    }

    #[test]
    fn reject_unresolved_aliases_and_ambiguous_functions() -> syn::Result<()> {
        let source = syn::parse_file(
            "mod a { pub fn decide() {} }
             mod b { pub fn decide() {} }
             pub use a::*;
             pub use b::*;
             type One = Two;
             type Two = One;
             type Missing = Unknown;
             type Pair = (bool, bool);
             type Generic<T> = T;
             type Projection = <Cart as Book>::Order;",
        )?;
        let scope = Scope::find(&source.items, "").unwrap();
        for ty in [
            "One",
            "Two",
            "Missing",
            "Pair",
            "Generic",
            "Generic<u8, u16>",
            "Projection",
        ] {
            assert!(scope.qualify(&syn::parse_str(ty)?).is_none(), "{ty}");
        }
        assert!(Scope::function(&source.items, "decide").is_none());
        Ok(())
    }
}
