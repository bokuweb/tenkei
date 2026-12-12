use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    path::{Path, PathBuf},
};

use syn::{
    Attribute, Block, Ident, Item, ItemMacro, LitStr, Token, Type, UseTree, bracketed,
    ext::IdentExt,
    parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned,
};
use tenkei::registry::{Law, Registry};

use super::{
    Resolution,
    cfg::{TargetCfg, TargetKind},
    law_baseline::{Binding, RegisteredLaw},
    ownership::{Aliases, ModuleChild, TestTarget, WorkspaceInputs, module_child},
};

type Failure = Box<dyn Error>;

struct Registration {
    law: Law,
    test: String,
}

impl Parse for Registration {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        fn field(input: ParseStream<'_>, expected: &str) -> syn::Result<()> {
            let key: Ident = input.parse()?;
            if key != expected {
                return Err(syn::Error::new(key.span(), format!("expected {expected}:")));
            }
            input.parse::<Token![:]>()?;
            Ok(())
        }

        fn string(input: ParseStream<'_>, key: &str) -> syn::Result<String> {
            field(input, key)?;
            let value = input.parse::<LitStr>()?.value();
            input.parse::<Token![,]>()?;
            Ok(value)
        }

        let id = string(input, "id")?;
        let statement = string(input, "statement")?;
        let authority = string(input, "authority")?;
        let limits = string(input, "limits")?;
        field(input, "owns")?;
        let list;
        bracketed!(list in input);
        let owns = Punctuated::<LitStr, Token![,]>::parse_terminated(&list)?
            .into_iter()
            .map(|path| path.value())
            .collect();
        input.parse::<Token![,]>()?;
        input.parse::<Token![fn]>()?;
        let test = input.parse::<Ident>()?.to_string();
        let arguments;
        parenthesized!(arguments in input);
        if !arguments.is_empty() {
            return Err(arguments.error("an oracle test cannot accept parameters"));
        }
        if input.peek(Token![->]) {
            input.parse::<Token![->]>()?;
            input.parse::<Type>()?;
        }
        input.parse::<Block>()?;
        Ok(Self {
            law: Law {
                id,
                statement,
                authority,
                limits,
                owns,
            },
            test,
        })
    }
}

pub(super) fn discover(
    workspace: &mut WorkspaceInputs,
    resolution: &Resolution<'_>,
) -> Result<Vec<RegisteredLaw>, Failure> {
    let package = resolution.package;
    if let Some(package) = package
        && !workspace.has_package(package)
    {
        return Err(format!("Cargo workspace has no package named {package:?}").into());
    }
    let mut registries = BTreeMap::new();
    let mut laws = Vec::new();
    for target in workspace.test_targets() {
        if package.is_some_and(|package| package != target.package) {
            continue;
        }
        workspace.include_test(&target.package, target.target.as_deref())?;
        let kind = target
            .target
            .as_deref()
            .map_or(TargetKind::TestLibrary, TargetKind::IntegrationTest);
        let Some(cfg) =
            TargetCfg::load(&target.package, kind, target.requires_features, resolution)?
        else {
            continue;
        };
        let directory = target
            .source
            .parent()
            .ok_or("Cargo test target has no source directory")?
            .to_owned();
        let mut scanner = Scanner {
            workspace,
            target: &target,
            cfg,
            registries: &mut registries,
            laws: &mut laws,
            ancestors: BTreeSet::new(),
            registered: BTreeSet::new(),
        };
        scanner.file(&target.source, &[], &directory)?;
    }
    if laws.is_empty() {
        let location = package.map_or_else(String::new, |name| format!(" in package {name:?}"));
        return Err(format!("no native law tests found{location}; register a module-scope tenkei::oracle_test! in a Cargo library or integration test").into());
    }
    Ok(laws)
}

struct Scanner<'a> {
    workspace: &'a mut WorkspaceInputs,
    target: &'a TestTarget,
    cfg: TargetCfg,
    registries: &'a mut BTreeMap<String, Registry>,
    laws: &'a mut Vec<RegisteredLaw>,
    ancestors: BTreeSet<PathBuf>,
    registered: BTreeSet<String>,
}

struct Source<'a> {
    path: &'a Path,
    id: String,
}

// A relative `tenkei::...` path can refer to an ordinary local module or
// import. Only the external package spelling is a discovery protocol.
fn relative_package_is_shadowed<'a>(items: impl IntoIterator<Item = &'a Item>) -> bool {
    fn imported_name(tree: &UseTree, parent: Option<&Ident>) -> bool {
        match tree {
            UseTree::Path(path) => imported_name(&path.tree, Some(&path.ident)),
            UseTree::Group(group) => group.items.iter().any(|item| imported_name(item, parent)),
            UseTree::Name(name) if name.ident == "self" => {
                parent.is_some_and(|name| name == "tenkei")
            }
            UseTree::Name(name) => parent.is_some() && name.ident == "tenkei",
            UseTree::Rename(rename) => {
                rename.rename == "tenkei" && (parent.is_some() || rename.ident != "tenkei")
            }
            UseTree::Glob(_) => false,
        }
    }
    items.into_iter().any(|item| match item {
        Item::Mod(module) => module.ident == "tenkei",
        Item::Use(import) => imported_name(&import.tree, None),
        Item::ExternCrate(import) => import.rename.as_ref().is_some_and(|(_, alias)| {
            alias == "tenkei" && import.ident != "tenkei" && import.ident != "self"
        }),
        _ => false,
    })
}

fn registers_law(item: &ItemMacro, imports: &Aliases, shadowed: bool) -> bool {
    let path = &item.mac.path;
    let mut names = path
        .segments
        .iter()
        .map(|part| part.ident.unraw().to_string())
        .collect::<Vec<_>>();
    let mut absolute = path.leading_colon.is_some();
    let mut seen = BTreeSet::new();
    while !absolute && names[0] != "tenkei" {
        let Some(target) = imports.unique(&names[0]) else {
            return false;
        };
        if !seen.insert(names[0].clone()) {
            return false;
        }
        absolute = target.first().is_some_and(|head| head == "::");
        names.splice(0..1, target[usize::from(absolute)..].iter().cloned());
    }
    (absolute || !shadowed) && names == ["tenkei", "oracle_test"]
}

fn discovery_attributes(item: &Item) -> Option<&[Attribute]> {
    match item {
        Item::Macro(item) if item.ident.is_none() => Some(&item.attrs),
        Item::Mod(item) => Some(&item.attrs),
        Item::Use(item) => Some(&item.attrs),
        Item::ExternCrate(item) => Some(&item.attrs),
        _ => None,
    }
}

impl Scanner<'_> {
    fn file(&mut self, path: &Path, modules: &[String], directory: &Path) -> Result<(), Failure> {
        let Some((canonical, source)) = self
            .workspace
            .read_test_source(&self.target.package, path)?
        else {
            return Ok(());
        };
        if self
            .cfg
            .attributes(&source.attrs)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .is_none()
        {
            return Ok(());
        }
        if !self.ancestors.insert(canonical.clone()) {
            return Ok(());
        }
        let parent = path.parent().ok_or("Rust test source has no parent")?;
        let file = Source {
            path,
            id: self.workspace.test_source_id(&canonical)?,
        };
        self.items(&file, modules, directory, parent, &source.items)?;
        self.ancestors.remove(&canonical);
        Ok(())
    }

    fn items(
        &mut self,
        source: &Source<'_>,
        modules: &[String],
        directory: &Path,
        path_directory: &Path,
        items: &[Item],
    ) -> Result<(), Failure> {
        let mut active = Vec::new();
        for item in items {
            if let Some(attributes) = discovery_attributes(item)
                && let Some(attributes) = self.cfg.attributes(attributes).map_err(|error| {
                    format!(
                        "{}:{}: {error}",
                        source.path.display(),
                        item.span().start().line
                    )
                })?
            {
                active.push((item, attributes));
            }
        }
        let shadowed = relative_package_is_shadowed(active.iter().map(|(item, _)| *item));
        let mut imports = Aliases::default();
        for (item, _) in &active {
            if let Item::Use(import) = item {
                imports.add_use(import);
            }
        }
        for (item, attributes) in active {
            match item {
                Item::Macro(item) if registers_law(item, &imports, shadowed) => {
                    let location =
                        || format!("{}:{}", source.path.display(), item.span().start().line);
                    let registration: Registration =
                        syn::parse2(item.mac.tokens.clone()).map_err(|error| {
                            format!("{}: invalid oracle test registration: {error}", location())
                        })?;
                    let test = [modules, &[registration.test]].concat().join("::");
                    if !self.registered.insert(test.clone()) {
                        return Err(
                            format!("{}: duplicate oracle test {test:?}", location()).into()
                        );
                    }
                    let id = registration.law.id.clone();
                    let registry = self.registries.entry(source.id.clone()).or_default();
                    registry
                        .register(registration.law)
                        .map_err(|error| format!("{}: {error}", location()))?;
                    self.laws.push(RegisteredLaw {
                        file: Some(source.id.clone()),
                        owns: registry.get(&id)?.owns.clone(),
                        binding: Binding {
                            law: id,
                            package: self.target.package.clone(),
                            target: self.target.target.clone(),
                            test,
                        },
                    });
                }
                Item::Mod(module) => {
                    let name = module.ident.to_string();
                    let child = [modules, &[name]].concat();
                    let member = module.ident.unraw().to_string();
                    match module_child(
                        module,
                        &member,
                        directory,
                        path_directory,
                        attributes.path.as_deref(),
                    ) {
                        Some(ModuleChild::Inline(items, nested)) => {
                            self.items(source, &child, &nested, &nested, items)?;
                        }
                        Some(ModuleChild::File(path, next_directory)) => {
                            self.file(&path, &child, &next_directory)?;
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_literal_registration_and_returning_test() {
        let registration: Registration = syn::parse_str(
            r#"
            id: "fixture.law",
            statement: "an invariant",
            authority: "fixture",
            limits: "test",
            owns: ["src/lib.rs#run", "src/input.rs",],
            fn r#match() -> Result<(), String> {
                Ok(())
            }
        "#,
        )
        .unwrap();
        assert_eq!(registration.test, "r#match");
        assert_eq!(registration.law.owns, ["src/lib.rs#run", "src/input.rs"]);
    }

    #[test]
    fn malformed_literals_and_arguments_are_rejected() {
        let metadata = r#"id: "ok", statement: "a", authority: "fixture", limits: "small", owns: ["src/lib.rs"],"#;
        assert!(
            syn::parse_str::<Registration>(&format!("{metadata} fn check(value: usize) {{}}"))
                .is_err()
        );
        let metadata = metadata.replace(r#""ok""#, "concat!(\"o\", \"k\")");
        assert!(syn::parse_str::<Registration>(&format!("{metadata} fn check() {{}}")).is_err());
    }
}
