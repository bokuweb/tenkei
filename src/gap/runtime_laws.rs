use std::{
    error::Error,
    path::{Path, PathBuf},
};

use super::{
    CargoFeatures, Ownership, Position, Resolution, ResolvedOwnership, Span, law_discovery,
    ownership::WorkspaceInputs,
};

pub(crate) struct RuntimeLaw {
    pub(crate) file: String,
    pub(crate) id: String,
    pub(crate) package: String,
    pub(crate) target: Option<String>,
    pub(crate) test: String,
    ownership: ResolvedOwnership,
}

impl RuntimeLaw {
    pub(crate) fn files(&self) -> impl Iterator<Item = &str> {
        self.ownership.files()
    }

    pub(crate) fn owns(
        &self,
        file: &str,
        source: &str,
        line: usize,
        byte_column: usize,
        operator_len: usize,
    ) -> bool {
        operator_span(source, line, byte_column, operator_len)
            .is_some_and(|span| self.ownership.owns_span(file, &span))
    }
}

pub(crate) fn runtime_laws(
    directory: &Path,
    package: &str,
    features: &[String],
    all_features: bool,
    no_default_features: bool,
    law: Option<&str>,
    probe_timeout: Option<std::time::Duration>,
) -> Result<(PathBuf, Vec<RuntimeLaw>), Box<dyn Error>> {
    let mut cargo_features = CargoFeatures {
        all: all_features,
        no_default: no_default_features,
        ..CargoFeatures::default()
    };
    for feature in features {
        cargo_features.insert(feature)?;
    }
    let directory = directory.canonicalize()?;
    let probe_target = tempfile::tempdir()?;
    let resolution = Resolution {
        package: Some(package),
        directory: Some(&directory),
        target_directory: Some(probe_target.path()),
        features: &cargo_features,
        campaign_seed: None,
        probe_timeout,
    };
    let mut workspace = WorkspaceInputs::load(resolution.directory)?;
    let registrations = law_discovery::discover(&mut workspace, &resolution)?;
    let mut runtime = Vec::new();
    for registration in registrations {
        let binding = registration.binding;
        if law.is_some_and(|id| binding.law != id) {
            continue;
        }
        let file = registration
            .file
            .ok_or("discovered law has no source file")?;
        if !binding.valid_names() {
            return Err(format!(
                "invalid Cargo package, target, or exact test name for law {:?} in {file}",
                binding.law
            )
            .into());
        }
        let mut ownership = Ownership::default();
        for selector in &registration.owns {
            ownership.insert_selector(selector)?;
        }
        let ownership = ownership.resolve_with_cfg(&resolution, true)?;
        workspace.include_ownership(&ownership)?;
        runtime.push(RuntimeLaw {
            file,
            id: binding.law,
            package: binding.package,
            target: binding.target,
            test: binding.test,
            ownership,
        });
    }
    if runtime.is_empty() {
        return Err(law
            .map_or_else(
                || "no discovered runtime laws".to_owned(),
                |id| format!("no discovered law matches {id:?}"),
            )
            .into());
    }
    workspace.ensure_current()?;
    runtime.sort_by(|a, b| {
        (&a.target, &a.test, &a.file, &a.id).cmp(&(&b.target, &b.test, &b.file, &b.id))
    });
    Ok((workspace.root().to_path_buf(), runtime))
}

fn operator_span(source: &str, line: usize, byte_column: usize, len: usize) -> Option<Span> {
    let line_source = source.split('\n').nth(line.checked_sub(1)?)?;
    let offset = byte_column.checked_sub(1)?;
    let end = offset.checked_add(len)?;
    if !matches!(
        line_source.get(offset..end)?,
        "==" | "!=" | "<" | ">" | "<=" | ">="
    ) {
        return None;
    }
    // syn assigns first-line columns after removing a BOM and shebang text.
    let prefix = if line == 1 {
        let without_bom = source.strip_prefix('\u{feff}').unwrap_or(source);
        if without_bom.starts_with("#!") && syn::parse_file(source).ok()?.shebang.is_some() {
            return None;
        }
        source.len() - without_bom.len()
    } else {
        0
    };
    let start_column = line_source.get(prefix..offset)?.chars().count() + 1;
    Some(Span {
        start: Position {
            line,
            column: start_column,
        },
        end: Position {
            line,
            column: start_column + len,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn operator_byte_coordinates_match_syn_after_bom_shebang_and_unicode() {
        let source = "\u{feff}fn compare(café: i64) -> bool { café <= 1 }";
        let byte_column = source.find("<=").unwrap() + 1;
        let lexed = syn::parse_file(source).unwrap();
        let syn::Item::Fn(function) = &lexed.items[0] else {
            unreachable!()
        };
        let syn::Stmt::Expr(syn::Expr::Binary(expression), _) = &function.block.stmts[0] else {
            unreachable!()
        };
        let expected = syn::spanned::Spanned::span(&expression.op);
        let actual = operator_span(source, 1, byte_column, 2).unwrap();
        assert_eq!(actual.start.column, expected.start().column + 1);
        assert_eq!(actual.end.column, expected.end().column + 1);
        assert!(operator_span(source, 1, byte_column - 1, 2).is_none());
        assert!(operator_span(source, 1, byte_column, 0).is_none());

        let source = "\u{feff}#!/usr/bin/env rust ==\r\nfn compare() -> bool { 0 == 1 }";
        let first = source.lines().next().unwrap();
        assert!(operator_span(source, 1, first.find("==").unwrap() + 1, 2).is_none());
        let second = source.lines().nth(1).unwrap();
        let span = operator_span(source, 2, second.find("==").unwrap() + 1, 2).unwrap();
        assert_eq!(
            span.start,
            Position {
                line: 2,
                column: second.find("==").unwrap() + 1
            }
        );
    }

    #[test]
    fn owns_exact_positions_in_the_selected_snapshot_with_feature_gated_code() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        let member = workspace.join("pkg");
        fs::create_dir_all(member.join("tests")).unwrap();
        fs::create_dir_all(member.join("src")).unwrap();
        fs::write(
            workspace.join("Cargo.toml"),
            "[workspace]\nmembers = [\"pkg\"]\nresolver = \"3\"\n",
        )
        .unwrap();
        fs::write(member.join("Cargo.toml"), "[package]\nname = \"ownership\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\nextra=[]\n").unwrap();
        fs::write(
            workspace.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"ownership\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let implementation = concat!(
            "\u{feff}pub fn included(café: u8) -> bool { café == 1 && helper::has(café) }\r\n",
            "pub fn other(café: u8) -> bool { café == 2 }\r\n",
            "#[cfg(feature = \"extra\")] pub fn gated(café: u8) -> bool { café == 3 }\r\n",
            "mod helper;\r\n",
        );
        fs::write(member.join("src/lib.rs"), implementation).unwrap();
        let helper = "pub(super) fn has(café: u8) -> bool { café >= 1 }\n";
        fs::write(member.join("src/helper.rs"), helper).unwrap();
        fs::write(
            member.join("tests/checks.rs"),
            r#"
tenkei::oracle_test! {
    id: "scope.named",
    statement: "Use one function.",
    authority: "Runtime scope fixture.",
    limits: "First function.",
    owns: ["pkg/src/lib.rs#included"],
    fn named() {}
}
tenkei::oracle_test! {
    id: "scope.whole",
    statement: "Use the complete module.",
    authority: "Runtime scope fixture.",
    limits: "Whole file.",
    owns: ["pkg/src/lib.rs"],
    fn whole() {}
}
"#,
        )
        .unwrap();
        let (located, laws) =
            runtime_laws(&member, "ownership", &[], false, false, None, None).unwrap();
        assert_eq!(located, workspace.canonicalize().unwrap());
        assert_eq!(laws.len(), 2);
        assert_eq!(laws[0].file, "pkg/tests/checks.rs");
        assert_eq!(laws[0].id, "scope.named");
        assert_eq!(laws[0].package, "ownership");
        assert_eq!(laws[0].target.as_deref(), Some("checks"));
        assert_eq!(laws[0].test, "named");
        assert_eq!(
            laws[0].files().collect::<Vec<_>>(),
            ["pkg/src/helper.rs", "pkg/src/lib.rs"]
        );
        assert!(laws[0].owns(
            "pkg/src/helper.rs",
            helper,
            1,
            helper.find(">=").unwrap() + 1,
            2,
        ));
        let owns = |law: &RuntimeLaw, line| {
            let text = implementation.lines().nth(line - 1).unwrap();
            law.owns(
                "pkg/src/lib.rs",
                implementation,
                line,
                text.find("==").unwrap() + 1,
                2,
            )
        };
        assert!(owns(&laws[0], 1));
        assert!(!owns(&laws[0], 2));
        assert!(owns(&laws[1], 2));
        assert!(!owns(&laws[1], 3));
        let (_, laws) = runtime_laws(
            &member,
            "ownership",
            &["extra".into()],
            false,
            false,
            Some("scope.whole"),
            None,
        )
        .unwrap();
        assert_eq!(laws.len(), 1);
        assert!(owns(&laws[0], 3));
    }
}
