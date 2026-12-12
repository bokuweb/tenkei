use std::collections::{BTreeSet, VecDeque};
use syn::{Item, Path, PathArguments, UseTree, Visibility};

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

    pub fn qualify(&self, path: &Path) -> Option<String> {
        if path.leading_colon.is_some()
            || path
                .segments
                .iter()
                .any(|s| !matches!(s.arguments, PathArguments::None))
        {
            return None;
        }
        let parts = path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>();
        self.resolve(&parts, &mut Search::new()).ok().flatten()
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
                let Ok(Some(target)) = scope.lookup(&name, &mut Search::new(), true) else {
                    continue;
                };
                let path = format!("{prefix}{name}");
                if target == ty {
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
                    Item::Use(u)
                        if matches!(u.vis, Visibility::Public(_)) && u.leading_colon.is_none() =>
                    {
                        imports(&u.tree, &mut Vec::new(), &mut |name, parts| {
                            if let Some(name) = name {
                                names.insert(name.to_owned());
                            } else if let Ok(Some(target)) =
                                scope.resolve(parts, &mut Search::new())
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

    fn resolve(&self, parts: &[String], search: &mut Search) -> Result<Option<String>, ()> {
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
        for part in parts {
            let Some(scope) = Self::find(self.root, &module) else {
                return Ok(None);
            };
            let Some(target) = scope.lookup(part, search, false)? else {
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
    ) -> Result<Option<String>, ()> {
        let key = self
            .path
            .iter()
            .map(String::as_str)
            .chain([name])
            .collect::<Vec<_>>()
            .join("::");
        if search.active.contains(&key) {
            return Ok(None);
        }
        search.remaining = search.remaining.checked_sub(1).ok_or(())?;
        if search.active.len() >= 128 {
            return Err(());
        }
        let mut named = None;
        let mut globs = Vec::new();
        for item in self.items {
            match item {
                Item::Mod(m) if m.ident == name => {
                    return Ok((!exported || matches!(m.vis, Visibility::Public(_))).then_some(key));
                }
                Item::Struct(s) if s.ident == name => {
                    return Ok((!exported || matches!(s.vis, Visibility::Public(_))).then_some(key));
                }
                Item::Trait(t) if t.ident == name => {
                    return Ok((!exported || matches!(t.vis, Visibility::Public(_))).then_some(key));
                }
                Item::Type(t) if t.ident == name => return Err(()),
                Item::Enum(e) if e.ident == name => return Err(()),
                Item::Union(u) if u.ident == name => return Err(()),
                Item::Use(u)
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
        search.active.insert(key.clone());
        let mut found = None;
        let glob = named.is_none();
        for path in named.unwrap_or(globs) {
            let Some(mut target) = self.resolve(&path, search)? else {
                continue;
            };
            if glob {
                let Some(scope) = Self::find(self.root, &target) else {
                    continue;
                };
                let Some(item) = scope.lookup(name, search, exported)? else {
                    continue;
                };
                target = item;
            }

            if found.as_ref().is_some_and(|previous| previous != &target) {
                return Err(());
            }
            found = Some(target);
        }
        search.active.remove(&key);
        Ok(found)
    }
}

struct Search {
    active: BTreeSet<String>,
    remaining: usize,
}

impl Search {
    fn new() -> Self {
        Self {
            active: BTreeSet::new(),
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
}
