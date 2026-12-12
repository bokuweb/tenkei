use super::{Failure, TARGET, body, compile};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default)]
pub(super) struct Libraries {
    pub root: String,
    paths: BTreeMap<String, Vec<PathBuf>>,
}

impl Libraries {
    pub fn collect(
        mut cargo: Command,
        root: &Path,
        manifest: &Path,
        function: &str,
        original: &str,
    ) -> Result<Self, Failure> {
        let messages = root.join("artifacts.jsonl");
        compile(
            cargo
                .args(["--message-format=json-render-diagnostics", "--config"])
                .arg(format!(
                    r#"target.{TARGET}.rustflags=["--emit=mir,link","-Ztrim-diagnostic-paths=no"]"#
                ))
                .args(["--", "-Ztrim-diagnostic-paths=no", "--emit=mir"])
                .stdout(fs::File::create(&messages)?),
        )?;
        let mut libraries = Self::default();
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

    pub fn resolve(&self, current: &str, path: &str) -> Option<(String, String, String)> {
        if path
            .split("::")
            .any(|s| !syn::parse_str::<syn::Ident>(s).is_ok_and(|id| id == s))
        {
            return None;
        }
        let local = self.read(current)?;
        let mut found = body(&local, path)
            .ok()
            .map(|source| (current.to_owned(), path.to_owned(), source.to_owned()));
        if let Some((library, item)) = path.split_once("::")
            && self.paths.contains_key(library)
        {
            let external = self.read(library)?;
            if let Ok(source) = body(&external, item) {
                if found.is_some() {
                    return None;
                }
                found = Some((library.to_owned(), item.to_owned(), source.to_owned()));
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
