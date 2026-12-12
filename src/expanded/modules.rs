use syn::{Item, Path, PathArguments, UseTree, Visibility};

pub(super) struct Scope<'a> {
    pub items: &'a [Item],
    pub public: bool,
    path: Vec<String>,
}

impl<'a> Scope<'a> {
    pub fn find(mut items: &'a [Item], path: &str) -> Option<Self> {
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
        let mut parts = path.segments.iter().map(|s| s.ident.to_string());
        let first = parts.next()?;
        let mut names = self.path.clone();
        let mut imports = Vec::new();
        for item in self.items {
            if let Item::Use(u) = item
                && u.leading_colon.is_none()
            {
                imported(&u.tree, &first, &mut Vec::new(), &mut imports);
            }
        }
        let prefix = match imports.as_slice() {
            [] => vec![first],
            [one] => {
                if !matches!(one.first()?.as_str(), "self" | "super" | "crate") {
                    names.clear();
                }
                one.clone()
            }
            _ => return None,
        };
        for part in prefix.into_iter().chain(parts) {
            match part.as_str() {
                "crate" => names.clear(),
                "super" => {
                    names.pop()?;
                }
                "self" => {}
                _ => names.push(part),
            }
        }
        Some(names.join("::"))
    }
}

fn imported(tree: &UseTree, name: &str, prefix: &mut Vec<String>, found: &mut Vec<Vec<String>>) {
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
        UseTree::Name(item) if item.ident == "self" => {
            if prefix.last().is_some_and(|part| part == name) {
                found.push(prefix.clone());
            }
        }
        UseTree::Name(item) if item.ident == name => {
            found.push([prefix.as_slice(), &[name.to_owned()]].concat());
        }
        UseTree::Rename(item) if item.rename == name => {
            let mut target = prefix.clone();
            if item.ident != "self" {
                target.push(item.ident.to_string());
            }
            found.push(target);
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
            "pub mod shop {
                pub mod orders {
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
}
