use super::modules::{CallArgument, CallSite};
use super::{Failure, TARGET, body, compile, modules::Scope};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn applied(path: &str) -> Option<(&str, syn::PathArguments)> {
    if path.ends_with('>')
        && let Some((name, args)) = path.rsplit_once("::<")
    {
        let mut parsed = syn::parse_str::<syn::Path>(&format!("call::<{args}")).ok()?;
        return Some((name, parsed.segments.pop()?.into_value().arguments));
    }
    Some((path, syn::PathArguments::None))
}

fn substitute(source: &str, types: &BTreeMap<String, CallArgument>) -> String {
    if types.is_empty() {
        return source.to_owned();
    }
    let mut text = String::with_capacity(source.len());
    let mut offset = 0;
    for word in source.split_inclusive(|c: char| !c.is_alphanumeric() && c != '_') {
        let token = word.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
        let before = &source[..offset];
        let after = &source[offset + token.len()..];
        let replacement = match types.get(token) {
            Some(CallArgument::Constant { operand, .. })
                if before.ends_with("const ") && after.starts_with([',', ')', ';', ']']) =>
            {
                operand
            }
            Some(CallArgument::Constant { value, .. })
                if (before.ends_with('<') || before.ends_with(", "))
                    && after.starts_with(['>', ',']) =>
            {
                value
            }
            Some(CallArgument::Type(ty))
                if [": ", "-> ", "<", ", ", "&", "&mut "]
                    .iter()
                    .any(|marker| before.ends_with(marker))
                    && (after.starts_with(['>', ',', ')', ';'])
                        || after.starts_with(" as ")
                        || after.starts_with(" {")) =>
            {
                ty
            }
            _ => token,
        };
        text.push_str(replacement);
        text.push_str(&word[token.len()..]);
        offset += word.len();
    }
    text
}

pub(super) struct Callee {
    pub mir: String,
    pub specialized: Option<String>,
}

impl Callee {
    fn new(mir: &str, types: &BTreeMap<String, CallArgument>) -> Self {
        Self {
            mir: mir.into(),
            specialized: (!types.is_empty()).then(|| substitute(mir, types)),
        }
    }

    pub fn free(
        items: &[syn::Item],
        definition: &str,
        mir: &str,
        site: CallSite,
        supplied: &syn::PathArguments,
    ) -> Option<Self> {
        let (module, name) = definition.rsplit_once("::").unwrap_or(("", definition));
        let scope = Scope::find(items, module)?;
        let function = scope.items.iter().find_map(|item| match item {
            syn::Item::Fn(f) if f.sig.ident == name => Some(f),
            _ => None,
        })?;
        let types = scope.call_types(site, &function.sig, supplied)?;
        Some(Self::new(mir, &types))
    }

    pub fn decision(&self) -> &str {
        self.specialized.as_deref().unwrap_or(&self.mir)
    }
}

enum Dispatch<'a> {
    Inherent,
    Scoped(&'a str),
    Trait(&'a str),
}

#[derive(Default)]
pub(super) struct Libraries {
    pub root: String,
    paths: BTreeMap<String, Vec<PathBuf>>,
    items: Vec<syn::Item>,
}

impl Libraries {
    pub fn inputs(items: Vec<syn::Item>) -> Self {
        Self {
            items,
            ..Self::default()
        }
    }

    pub fn input_record(&self, ty: &str) -> Option<(String, &syn::FieldsNamed)> {
        let record = self.structure(ty)?;
        let item = record.item;
        let syn::Fields::Named(fields) = &item.fields else {
            return None;
        };
        if !matches!(item.vis, syn::Visibility::Public(_))
            || fields.named.is_empty()
            || fields
                .named
                .iter()
                .any(|f| !matches!(f.vis, syn::Visibility::Public(_)))
            || item
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("non_exhaustive"))
        {
            return None;
        }
        let constructor = if record.public {
            ty.split_once('<').map_or(ty, |(base, _)| base).to_owned()
        } else {
            Scope::public_path(&self.items, ty)?
        };
        Some((constructor, fields))
    }

    pub fn collect(
        mut cargo: Command,
        root: &Path,
        manifest: &Path,
        function: &str,
        original: &str,
        items: Vec<syn::Item>,
    ) -> Result<Self, Failure> {
        let mut libraries = Self::inputs(items);
        if !original.contains(" -> [return: ") {
            return Ok(libraries);
        }
        let messages = root.join("artifacts.jsonl");
        compile(
            cargo
                .args(["--message-format=json-render-diagnostics", "--config"])
                .arg(format!(
                    r#"target.{TARGET}.rustflags=["--emit=mir,link","-Ztrim-diagnostic-paths=no"]"#
                ))
                .args(["--", "-Ztrim-diagnostic-paths=no", "--emit=mir,llvm-ir"])
                .stdout(fs::File::create(&messages)?),
        )?;
        for line in fs::read_to_string(messages)?.lines() {
            let artifact: Value = serde_json::from_str(line)?;
            if artifact["reason"] != "compiler-artifact" {
                continue;
            }
            let Some(name) = artifact["target"]["name"].as_str() else {
                continue;
            };
            for file in artifact["filenames"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let path = Path::new(file);
                let Some(stem) = path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .and_then(|f| f.strip_suffix(".rmeta"))
                    .and_then(|f| f.strip_prefix("lib"))
                else {
                    continue;
                };
                let mir = path.with_file_name(format!("{stem}.mir"));
                if !mir.is_file() {
                    continue;
                }
                if artifact["manifest_path"].as_str().map(Path::new) == Some(manifest) {
                    libraries.root = name.to_owned();
                }
                libraries.paths.entry(name.into()).or_default().push(mir);
            }
        }
        let caller = libraries
            .read(&libraries.root)
            .ok_or("missing or ambiguous caller MIR")?;
        if body(&caller, function)? != original {
            return Err("caller changed while collecting dependency MIR".into());
        }
        Ok(libraries)
    }

    fn read(&self, name: &str) -> Option<String> {
        let [path] = self.paths.get(name)?.as_slice() else {
            return None;
        };
        fs::read_to_string(path).ok()
    }

    pub fn fields(&self, ty: &str) -> Option<&syn::Fields> {
        Some(&self.structure(ty)?.item.fields)
    }

    fn structure(&self, ty: &str) -> Option<super::modules::Record<'_>> {
        Scope::record(&self.items, ty)
    }

    pub fn field_type(&self, ty: &str, field: &syn::Field) -> Option<String> {
        self.structure(ty)?.field_type(field)
    }

    pub fn promoted(&self, name: &str) -> Option<(String, String)> {
        let mir = self.read(&self.root)?;
        let prefix = format!("const {name}: &");
        let mut parts = mir.split(&prefix);
        parts.next()?;
        let (ty, body) = parts.next()?.split_once(" = {\n")?;
        if parts.next().is_some() {
            return None;
        }
        let (_, block) = body.split_once("\n}\n")?.0.split_once("bb0: {\n")?;
        let mut lines = block.lines().map(str::trim);
        let (slot, init) = lines.next()?.strip_suffix(';')?.split_once(" = ")?;
        if lines.next()? != format!("_0 = &{slot};")
            || lines.next()? != "return;"
            || lines.next()? != "}"
            || lines.next().is_some()
        {
            return None;
        }
        Some((ty.into(), init.into()))
    }

    fn method(
        &self,
        mir: &str,
        ty: &str,
        dispatch: Dispatch,
        method: &str,
        supplied: &syn::PathArguments,
    ) -> Option<Callee> {
        if !super::scalar::scalar_type(ty) {
            self.structure(ty)?;
        }
        let signature = format!(">::{method}(_1: ");
        let mut found = None;
        for line in mir
            .lines()
            .filter(|line| line.starts_with("fn ") && line.contains(&signature))
        {
            let (name, _) = line.strip_prefix("fn ")?.rsplit_once("(_1: ")?;
            let Some((prefix, _)) = name.split_once("<impl at ") else {
                continue;
            };
            if let Dispatch::Scoped(expected) = dispatch
                && prefix != expected
            {
                continue;
            }
            let module = prefix.strip_suffix("::").unwrap_or(prefix);
            let scope = Scope::find(&self.items, module)?;
            for item in scope.items {
                let syn::Item::Impl(i) = item else { continue };
                let matches_trait = match (&i.trait_, &dispatch) {
                    (None, Dispatch::Inherent | Dispatch::Scoped(_)) => true,
                    (Some((None, path, _)), Dispatch::Trait(name)) => {
                        scope.qualify(path).as_deref() == Some(*name)
                    }
                    _ => false,
                };
                if !matches_trait {
                    continue;
                }
                for member in &i.items {
                    let syn::ImplItem::Fn(f) = member else {
                        continue;
                    };
                    if f.sig.ident != method || f.sig.receiver().is_none() {
                        continue;
                    }
                    let Some(types) = scope.call_types(CallSite::Method(i, ty), &f.sig, supplied)
                    else {
                        continue;
                    };
                    let header = substitute(line, &types);
                    let (_, param) = header.split_once(&signature)?;
                    if !param
                        .strip_prefix("&mut ")
                        .or_else(|| param.strip_prefix('&'))
                        .unwrap_or(param)
                        .strip_prefix(ty)
                        .is_some_and(|rest| rest.starts_with(", ") || rest.starts_with(") ->"))
                    {
                        continue;
                    }
                    if found.is_some() {
                        return None;
                    }
                    found = Some(Callee::new(body(mir, name).ok()?, &types));
                }
            }
        }
        found
    }

    fn dependency_body<'a>(
        &self,
        current: &str,
        library: &str,
        item: &'a str,
        mir: &'a str,
    ) -> Option<(&'a str, &'a str)> {
        let suffix = format!("::{item}");
        let mut candidates: Vec<_> = mir
            .lines()
            .filter_map(|line| {
                let (path, _) = line.strip_prefix("fn ")?.split_once('(')?;
                (path == item || path.ends_with(&suffix)).then_some(path)
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        if candidates.as_slice() != [item] {
            if current != self.root {
                return None;
            }
            let [caller] = self.paths.get(current)?.as_slice() else {
                return None;
            };
            let llvm = fs::read_to_string(caller.with_extension("ll")).ok()?;
            let prefix = format!("{library}::");
            let calls: BTreeSet<_> = llvm
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("; call ")
                        .or_else(|| line.strip_prefix("; invoke "))?
                        .strip_prefix(&prefix)
                })
                .collect();
            candidates.retain(|path| calls.contains(path));
        }
        let [target] = candidates.as_slice() else {
            return None;
        };
        Some((target, body(mir, target).ok()?))
    }

    pub fn resolve(&self, current: &str, path: &str) -> Option<(String, String, Callee)> {
        let local = self.read(current)?;
        let (callee, supplied) = applied(path)?;
        if current == self.root
            && let Some((receiver, method)) = callee.rsplit_once("::")
        {
            let canonical;
            let target = if let Some((base, args)) = receiver.split_once("::<")
                && !base.contains('<')
                && !args.starts_with("impl ")
            {
                canonical = format!("{base}<{args}");
                self.structure(&canonical)
                    .map(|_| (canonical.as_str(), Dispatch::Inherent))
            } else if let Some(inner) = receiver.strip_suffix('>') {
                if let Some((prefix, ty)) = inner.split_once("<impl ") {
                    Some((ty, Dispatch::Scoped(prefix)))
                } else {
                    let (ty, interface) = inner.strip_prefix('<')?.split_once(" as ")?;
                    Some((ty, Dispatch::Trait(interface)))
                }
            } else {
                self.structure(receiver)
                    .map(|_| (receiver, Dispatch::Inherent))
            };
            if let Some((ty, dispatch)) = target {
                if self.paths.contains_key(ty.split("::").next()?) || body(&local, path).is_ok() {
                    return None;
                }
                let source = self.method(&local, ty, dispatch, method, &supplied)?;
                return Some((current.into(), path.into(), source));
            }
        }
        if !supplied.is_none() {
            if current != self.root || self.paths.contains_key(callee.split("::").next()?) {
                return None;
            }
            return Some((
                current.into(),
                path.into(),
                Callee::free(
                    &self.items,
                    callee,
                    body(&local, callee).ok()?,
                    CallSite::Function,
                    &supplied,
                )?,
            ));
        }
        if path
            .split("::")
            .any(|s| !syn::parse_str::<syn::Ident>(s).is_ok_and(|id| id == s))
        {
            return None;
        }
        let mut found = body(&local, path).ok().map(|source| {
            (
                current.to_owned(),
                path.to_owned(),
                Callee::new(source, &BTreeMap::new()),
            )
        });
        if let Some((library, item)) = path.split_once("::")
            && self.paths.contains_key(library)
        {
            let external = self.read(library)?;
            if let Some((target, source)) = self.dependency_body(current, library, item, &external)
            {
                if found.is_some() {
                    return None;
                }
                found = Some((
                    library.to_owned(),
                    target.to_owned(),
                    Callee::new(source, &BTreeMap::new()),
                ));
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn construct_only_publicly_reachable_inputs() -> Result<(), Failure> {
        let libraries = Libraries {
            items: syn::parse_file(
                "mod hidden {
                    pub struct Cart { pub flag: bool }
                    pub struct Secret { pub flag: bool }
                    pub struct Closed { flag: bool }
                    #[non_exhaustive] pub struct Future { pub flag: bool }
                    pub mod nested { pub struct Stock { pub count: u32 } }
                 }
                 mod catalog {
                    pub use crate::hidden::{Cart as Order, nested as products, Closed, Future};
                    pub(crate) use crate::hidden::Secret;
                 }
                 pub mod api {
                    pub use crate::catalog::*;
                    pub use crate::api as cycle;
                 }
                 pub use hidden::Secret as _;
                 pub mod shadow {
                    pub use crate::hidden::*;
                    use crate::hidden::Secret;
                 }",
            )?
            .items,
            ..Libraries::default()
        };
        for (ty, expected) in [
            ("hidden::Cart", Some("api::Order")),
            ("hidden::nested::Stock", Some("api::products::Stock")),
            ("hidden::Secret", None),
            ("hidden::Closed", None),
            ("hidden::Future", None),
        ] {
            assert_eq!(
                libraries.input_record(ty).map(|record| record.0).as_deref(),
                expected,
                "{ty}"
            );
        }
        Ok(())
    }

    #[test]
    fn specialize_nested_records_before_flattening_arguments() -> Result<(), Failure> {
        let libraries = Libraries {
            items: syn::parse_file(
                "mod model {
                    pub struct Batch<T, const N: usize> { pub value: T }
                    pub struct Pair<T, U = bool> { pub left: T, pub right: U }
                    pub struct Private<T> { value: T }
                 }
                 pub use model::{Batch as Group, Pair, Private};",
            )?
            .items,
            ..Libraries::default()
        };
        let mir = "fn decide(_1: &model::Batch<model::Pair<bool>, 3>) -> bool {
            bb0: {
                _0 = copy (((*_1).0: model::Pair<bool>).1: bool);
                return;
            }
        }";
        let (decision, inputs) = super::super::scalar::project(
            mir,
            "decide",
            &libraries,
            &mut BTreeMap::new(),
            super::super::scalar::Observation::Return,
        )?;
        assert_eq!(
            decision,
            "pub fn decide(arg0: bool, arg1: bool) -> bool { arg1 }"
        );
        assert_eq!(
            inputs.original,
            ["&original::Group { value: original::Pair { left: arg0, right: arg1 } }"]
        );
        for ty in [
            "model::Private<bool>",
            "model::Batch<bool>",
            "model::Pair<u8, bool, bool>",
            "model::Batch<Unknown, 3>",
        ] {
            assert!(libraries.input_record(ty).is_none(), "{ty}");
        }
        Ok(())
    }

    #[test]
    fn keep_qualified_receivers_and_impl_modules_distinct() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("store.mir");
        fs::write(
            &file,
            "fn rules::<impl at src/lib.rs:4:1: 4:20>::take(_1: &mut orders::Cart) -> bool {\n}\n",
        )?;
        let libraries = Libraries {
            root: "store".into(),
            paths: BTreeMap::from([("store".into(), vec![file])]),
            items: syn::parse_file(
                "struct Cart;
                 pub mod orders { pub struct Cart { pub flag: bool } }
                 mod hidden { pub struct Cart { pub flag: bool } }
                 mod rules {
                     use super::orders::Cart as Order;
                     impl Order { pub fn take(&mut self) -> bool { self.flag } }
                 }",
            )?
            .items,
        };
        assert!(libraries.input_record("orders::Cart").is_some());
        assert!(libraries.input_record("hidden::Cart").is_none());
        assert!(
            libraries
                .resolve("store", "rules::<impl orders::Cart>::take")
                .is_some()
        );
        for wrong in [
            "rules::<impl Cart>::take",
            "hidden::<impl orders::Cart>::take",
            "rules::<impl hidden::Cart>::take",
            "Cart::take",
        ] {
            assert!(libraries.resolve("store", wrong).is_none(), "{wrong}");
        }
        Ok(())
    }

    #[test]
    fn match_direct_and_scoped_generic_receivers() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("store.mir");
        fs::write(
            &file,
            "fn model::<impl at src/lib.rs:2:1: 2:45>::take(_1: &mut model::Batch<bool, 3>) -> bool {\n}\n",
        )?;
        let libraries = Libraries {
            root: "store".into(),
            paths: BTreeMap::from([("store".into(), vec![file])]),
            items: syn::parse_file(
                "mod model {
                    pub struct Batch<T, const N: usize> { pub value: T }
                    impl Batch<bool, 3> { pub fn take(&mut self) -> bool { self.value } }
                }",
            )?
            .items,
        };
        for valid in [
            "model::Batch::<bool, 3>::take",
            "model::<impl model::Batch<bool, 3>>::take",
        ] {
            assert!(libraries.resolve("store", valid).is_some(), "{valid}");
        }
        for invalid in [
            "model::Batch::<bool, 4>::take",
            "model::Batch::<u8, 3>::take",
            "model::Batch::take",
        ] {
            assert!(libraries.resolve("store", invalid).is_none(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn specialize_type_and_const_arguments_per_call() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("store.mir");
        fs::write(
            &file,
            "fn policy::check(_1: T) -> bool {\n    _0 = Eq(copy _1, const EXPECTED);\n}\n",
        )?;
        let libraries = Libraries {
            root: "store".into(),
            paths: BTreeMap::from([("store".into(), vec![file])]),
            items: syn::parse_file(
                "mod policy {
                    trait Flag {}
                    impl Flag for bool {}
                    pub fn check<T: Copy, const EXPECTED: bool>(value: T) -> bool where T: Flag { true }
                }",
            )?.items,
        };
        for expected in ["true", "false"] {
            let name = format!("policy::check::<bool, {expected}>");
            let (_, key, mir) = libraries.resolve("store", &name).unwrap();
            assert_eq!(key, name);
            assert!(mir.mir.contains("const EXPECTED"));
            assert!(mir.decision().contains("check(_1: bool)"));
            assert!(mir.decision().contains(&format!("const {expected})")));
        }
        for wrong in [
            "policy::check::<u8, true>",
            "policy::check::<bool>",
            "policy::check::<bool, 1>",
            "policy::check::<bool, false, true>",
        ] {
            assert!(libraries.resolve("store", wrong).is_none(), "{wrong}");
        }
        Ok(())
    }

    #[test]
    fn keep_generic_method_arguments_distinct_from_receiver_parameters() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("store.mir");
        let definition = "fn <impl at src/lib.rs:2:1: 2:45>::accept(_1: &Stock<F>, _2: Flag) -> bool {\n    _3 = copy ((*_1).0: F);\n    _0 = Eq(copy _2, const LIMIT);\n}\n";
        fs::write(&file, definition)?;
        let libraries = Libraries {
            root: "store".into(),
            paths: BTreeMap::from([("store".into(), vec![file.clone()])]),
            items: syn::parse_file(
                "struct Stock<F> { field: F }
                 impl<F: Copy> Stock<F> {
                     fn accept<Flag: Copy, const LIMIT: u8>(&self, value: Flag) -> bool { true }
                 }",
            )?
            .items,
        };
        let name = "Stock::<bool>::accept::<u8, 7>";
        let (_, _, mir) = libraries.resolve("store", name).unwrap();
        assert!(mir.decision().contains("accept(_1: &Stock<bool>, _2: u8)"));
        assert!(mir.decision().contains(".0: bool)"));
        assert!(mir.decision().contains("const 7_u8)"));
        for wrong in [
            "Stock::<bool>::accept::<u8, true>",
            "Stock::<bool>::accept",
            "Stock::accept::<u8, 7>",
        ] {
            assert!(libraries.resolve("store", wrong).is_none(), "{wrong}");
        }
        fs::write(
            &file,
            format!("{definition}{}", definition.replace("2:1", "4:1")),
        )?;
        assert!(libraries.resolve("store", name).is_none());
        Ok(())
    }

    #[test]
    fn match_methods_by_receiver_and_declared_impl() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("store.mir");
        let implementation = "fn <impl at src/lib.rs:4:1: 4:20>::accept(_1: &Cart) -> bool {\n}\n";
        fs::write(&file, implementation)?;
        let libraries = Libraries {
            root: "store".into(),
            paths: BTreeMap::from([("store".into(), vec![file.clone()])]),
            items: syn::parse_file(
                "struct Cart; trait Book {} impl Book for Cart { fn accept(&self) -> bool { true } }",
            )?
            .items,
        };
        let target = "<Cart as Book>::accept";
        assert!(libraries.resolve("store", target).is_some());
        for unknown in [
            "Cart::accept",
            "<Cart as Other>::accept",
            "<Bag as Book>::accept",
        ] {
            assert!(libraries.resolve("store", unknown).is_none());
        }
        fs::write(&file, implementation.replace("_1: &Cart", "_1: &Carton"))?;
        assert!(libraries.resolve("store", target).is_none());
        let other = implementation.replace("4:1", "7:1");
        fs::write(&file, format!("{implementation}{other}"))?;
        assert!(libraries.resolve("store", target).is_none());
        Ok(())
    }

    #[test]
    fn require_a_unique_dependency_definition_and_a_compiled_call() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let caller = dir.path().join("shop.mir");
        let dependency = dir.path().join("stock.mir");
        fs::write(&caller, "fn accept() {\n}\n")?;
        let source = "fn orders::claim(_1: bool) -> bool {\n}\n";
        fs::write(&dependency, source)?;
        let libraries = Libraries {
            root: "shop".into(),
            paths: BTreeMap::from([
                ("shop".into(), vec![caller.clone()]),
                ("stock".into(), vec![dependency.clone()]),
            ]),
            ..Libraries::default()
        };
        let resolve = || libraries.resolve("shop", "stock::claim");
        assert!(resolve().is_none());
        let llvm = caller.with_extension("ll");
        fs::write(
            &llvm,
            "; stock::orders::claim\n; call other::orders::claim\n",
        )?;
        assert!(resolve().is_none());
        fs::write(&llvm, "; call stock::orders::claim\n")?;
        assert_eq!(resolve().unwrap().1, "orders::claim");
        assert!(libraries.resolve("shop", "stock::wrong::claim").is_none());
        fs::write(
            dependency,
            format!("{source}fn claim(_1: bool) -> bool {{\n}}\n"),
        )?;
        assert_eq!(resolve().unwrap().1, "orders::claim");
        fs::write(
            &llvm,
            "; call stock::orders::claim\n; invoke stock::claim\n",
        )?;
        assert!(resolve().is_none());
        fs::write(&llvm, "; call stock::claim\n")?;
        assert_eq!(resolve().unwrap().1, "claim");
        fs::write(&llvm, "")?;
        assert!(resolve().is_none());
        Ok(())
    }

    #[test]
    fn do_not_guess_between_an_external_function_and_a_local_module() -> Result<(), Failure> {
        let dir = tempfile::tempdir()?;
        let caller = dir.path().join("caller.mir");
        let dependency = dir.path().join("stock.mir");
        fs::write(&caller, "fn stock::check(_1: bool) -> bool {\n}\n")?;
        fs::write(&dependency, "fn check(_1: bool) -> bool {\n}\n")?;
        let mut libraries = Libraries::default();
        libraries.paths.insert("order".into(), vec![caller.clone()]);
        libraries
            .paths
            .insert("stock".into(), vec![dependency.clone()]);
        assert!(libraries.resolve("order", "stock::check").is_none());
        fs::write(&caller, "fn check(_1: bool) -> bool {\n}\n")?;
        let (library, item, _) = libraries.resolve("order", "stock::check").unwrap();
        assert_eq!(library, "stock");
        assert_eq!(item, "check");
        libraries.paths.get_mut("stock").unwrap().push(dependency);
        assert!(libraries.resolve("order", "stock::check").is_none());
        Ok(())
    }
}
