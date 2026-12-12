use std::collections::BTreeSet;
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
        let mut search = Search {
            active: BTreeSet::new(),
            remaining: 4096,
        };
        self.resolve(&parts, &mut search).ok().flatten()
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
            let Some(target) = scope.lookup(part, search)? else {
                return Ok(None);
            };
            module = target;
        }
        Ok(Some(module))
    }

    fn lookup(&self, name: &str, search: &mut Search) -> Result<Option<String>, ()> {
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
        let mut imports = Imports::default();
        for item in self.items {
            match item {
                Item::Mod(m) if m.ident == name => return Ok(Some(key)),
                Item::Struct(s) if s.ident == name => return Ok(Some(key)),
                Item::Trait(t) if t.ident == name => return Ok(Some(key)),
                Item::Type(t) if t.ident == name => return Err(()),
                Item::Enum(e) if e.ident == name => return Err(()),
                Item::Union(u) if u.ident == name => return Err(()),
                Item::Use(u)
                    if u.leading_colon.is_none()
                        && !u.attrs.iter().any(|a| a.path().is_ident("prelude_import")) =>
                {
                    imported(&u.tree, name, &mut Vec::new(), &mut imports);
                }
                _ => {}
            }
        }
        search.active.insert(key.clone());
        let mut found = None;
        let candidates = if imports.named.is_empty() {
            imports.globs
        } else {
            imports.named
        };
        for path in candidates {
            if let Some(target) = self.resolve(&path, search)? {
                if found.as_ref().is_some_and(|previous| previous != &target) {
                    return Err(());
                }
                found = Some(target);
            }
        }
        search.active.remove(&key);
        Ok(found)
    }
}

struct Search {
    active: BTreeSet<String>,
    remaining: usize,
}

#[derive(Default)]
struct Imports {
    named: Vec<Vec<String>>,
    globs: Vec<Vec<String>>,
}

fn imported(tree: &UseTree, name: &str, prefix: &mut Vec<String>, found: &mut Imports) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            imported(&path.tree, name, prefix, found);
            prefix.pop();
        }
        UseTree::Group(group) => {
            for item in &group.items {
                imported(item, name, prefix, found);
            }
        }
        UseTree::Glob(_) => found
            .globs
            .push([prefix.as_slice(), &[name.to_owned()]].concat()),
        UseTree::Name(item) if item.ident == "self" => {
            if prefix.last().is_some_and(|part| part == name) {
                found.named.push(prefix.clone());
            }
        }
        UseTree::Name(item) if item.ident == name => {
            found
                .named
                .push([prefix.as_slice(), &[name.to_owned()]].concat());
        }
        UseTree::Rename(item) if item.rename == name => {
            let mut target = prefix.clone();
            if item.ident != "self" {
                target.push(item.ident.to_string());
            }
            found.named.push(target);
        }
        _ => {}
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
