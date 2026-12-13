use std::{
    collections::BTreeMap,
    io::{self, BufRead},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::IgnoredAny};

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Rejection {
    pub(super) site: String,
    code: String,
    message: String,
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoEvent {
    CompilerMessage {
        manifest_path: PathBuf,
        message: Diagnostic,
    },
    BuildFinished {
        success: bool,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Diagnostic {
    level: String,
    message: String,
    code: Option<ErrorCode>,
    spans: Vec<Span>,
    children: Vec<Diagnostic>,
}

#[derive(Deserialize)]
struct ErrorCode {
    code: String,
}

#[derive(Deserialize)]
struct Span {
    file_name: PathBuf,
    byte_start: usize,
    byte_end: usize,
    is_primary: bool,
    label: Option<String>,
    expansion: Option<IgnoredAny>,
    text: Vec<SourceLine>,
}

#[derive(Deserialize)]
struct SourceLine {
    text: String,
}

pub(super) fn rejections(
    mut output: impl BufRead,
    checkout: &Path,
    workspace: &Path,
    callee_ranges: &BTreeMap<PathBuf, BTreeMap<(usize, usize), String>>,
) -> io::Result<Vec<Rejection>> {
    let mut verdict = None;
    let mut rejected = BTreeMap::new();
    let mut line = Vec::new();
    while output.read_until(b'\n', &mut line)? != 0 {
        if !line.ends_with(b"\n") {
            return Ok(Vec::new());
        }
        let bytes = line.trim_ascii();
        if !bytes.starts_with(b"{") {
            // Procedural macros and compiler wrappers can print plain text.
            line.clear();
            continue;
        }
        let Ok(event) = serde_json::from_slice::<CargoEvent>(bytes) else {
            return Ok(Vec::new());
        };
        if verdict.is_some() {
            return Ok(Vec::new());
        }
        match event {
            CargoEvent::BuildFinished { success } => verdict = Some(success),
            CargoEvent::CompilerMessage {
                manifest_path,
                message,
            } if message.level == "error" && !message.is_abort_summary() => {
                let Some(rejection) =
                    message.rejection(checkout, workspace, &manifest_path, callee_ranges)
                else {
                    return Ok(Vec::new());
                };
                rejected.entry(rejection.site.clone()).or_insert(rejection);
            }
            CargoEvent::CompilerMessage { message, .. }
                if !matches!(
                    message.level.as_str(),
                    "warning" | "note" | "help" | "failure-note" | "error"
                ) =>
            {
                return Ok(Vec::new());
            }
            _ => {}
        }
        line.clear();
    }
    if verdict == Some(false) {
        Ok(rejected.into_values().collect())
    } else {
        Ok(Vec::new())
    }
}

impl Diagnostic {
    fn is_abort_summary(&self) -> bool {
        self.code.is_none()
            && self.spans.is_empty()
            && self.children.is_empty()
            && (self.message == "aborting due to 1 previous error"
                || self
                    .message
                    .strip_prefix("aborting due to ")
                    .and_then(|count| count.strip_suffix(" previous errors"))
                    .and_then(|count| count.parse::<u64>().ok())
                    .is_some_and(|count| count > 1))
    }

    fn rejection(
        self,
        checkout: &Path,
        workspace: &Path,
        manifest: &Path,
        callee_ranges: &BTreeMap<PathBuf, BTreeMap<(usize, usize), String>>,
    ) -> Option<Rejection> {
        let code = self.code?.code;
        let note = match code.as_str() {
            "E0277" => "required by a bound in `compare_scoped`",
            "E0308" => "function defined here",
            _ => return None,
        };
        let identifies_helper = self.children.iter().any(|child| {
            child.level == "note"
                && child.message == note
                && child.spans.iter().any(Span::is_helper_definition)
        });
        if !identifies_helper || !manifest.is_absolute() || manifest.file_name()? != "Cargo.toml" {
            return None;
        }
        let manifest = manifest.canonicalize().ok()?;
        if !manifest.starts_with(workspace) {
            return None;
        }
        let mut matches = self.spans.iter().filter_map(|span| {
            let callee = match code.as_str() {
                "E0277" => span.is_primary,
                "E0308" => {
                    !span.is_primary
                        && span.label.as_deref() == Some("arguments to this function are incorrect")
                }
                _ => false,
            };
            if !callee || span.expansion.is_some() {
                return None;
            }
            let path = workspace.join(&span.file_name).canonicalize().ok()?;
            let relative = path.strip_prefix(checkout).ok()?;
            callee_ranges
                .get(relative)?
                .get(&(span.byte_start, span.byte_end))
        });
        let site = matches.next()?.clone();
        if matches.next().is_some() {
            return None;
        }
        Some(Rejection {
            site,
            code,
            message: self.message,
        })
    }
}

impl Span {
    fn is_helper_definition(&self) -> bool {
        self.is_primary
            && self.expansion.is_none()
            && self.file_name.ends_with("src/mutation/scoped.rs")
            && self.text.iter().any(|line| {
                line.text
                    .trim_start()
                    .starts_with("pub fn compare_scoped<T: PrimitiveComparison>(")
            })
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Cursor};

    use serde_json::{Value, json};

    use super::*;

    fn fixture() -> tempfile::TempDir {
        let checkout = tempfile::tempdir().unwrap();
        fs::create_dir_all(checkout.path().join("member/src")).unwrap();
        fs::create_dir(checkout.path().join("member/examples")).unwrap();
        fs::write(checkout.path().join("member/Cargo.toml"), "").unwrap();
        fs::write(checkout.path().join("member/src/main.rs"), "").unwrap();
        checkout
    }

    fn span(source: &str, start: usize, end: usize, primary: bool) -> Value {
        json!({
            "file_name": source,
            "byte_start": start,
            "byte_end": end,
            "is_primary": primary,
            "expansion": null,
            "label": null,
            "text": []
        })
    }

    fn compiler_message(checkout: &Path, code: &str, start: usize) -> Value {
        let mut callee = span(
            "member/examples/../src/main.rs",
            start,
            start + 34,
            code == "E0277",
        );
        if code == "E0308" {
            callee["label"] = json!("arguments to this function are incorrect");
        }
        let mut definition = span("/tenkei/src/mutation/scoped.rs", 100, 120, true);
        definition["text"] = json!([{"text": "pub fn compare_scoped<T: PrimitiveComparison>("}]);
        json!({
            "reason": "compiler-message",
            "manifest_path": checkout.join("member/Cargo.toml"),
            "message": {
                "level": "error",
                "code": { "code": code },
                "message": "diagnostic",
                "spans": [callee, span("member/src/main.rs", 80, 95, code == "E0308")],
                "children": [{
                    "level": "note",
                    "message": if code == "E0277" {
                        "required by a bound in `compare_scoped`"
                    } else {
                        "function defined here"
                    },
                    "code": null,
                    "spans": [definition],
                    "children": []
                }],
            }
        })
    }

    fn reports(checkout: &Path, messages: &[Value]) -> Vec<Rejection> {
        let output = messages
            .iter()
            .map(|event| format!("{event}\n"))
            .collect::<String>();
        let candidates = BTreeMap::from([(
            PathBuf::from("member/src/main.rs"),
            BTreeMap::from([((11, 45), "first".into()), ((60, 94), "second".into())]),
        )]);
        rejections(Cursor::new(output), checkout, checkout, &candidates).unwrap()
    }

    #[test]
    fn maps_primary_trait_and_secondary_argument_spans_to_exact_candidates() {
        let checkout = fixture();
        let root = checkout.path().canonicalize().unwrap();
        let diagnostics = [
            compiler_message(&root, "E0308", 60),
            compiler_message(&root, "E0277", 11),
            json!({"reason": "build-finished", "success": false}),
        ];
        let reports = reports(&root, &diagnostics);
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].site, "first");
        assert_eq!(reports[0].code, "E0277");
        assert_eq!(reports[1].site, "second");
        assert_eq!(reports[1].code, "E0308");
    }

    #[test]
    fn rejects_only_with_complete_failed_build_and_no_unrelated_error() {
        let checkout = fixture();
        let root = checkout.path().canonicalize().unwrap();
        let mapped = compiler_message(&root, "E0277", 11);
        let failed = json!({"reason": "build-finished", "success": false});
        assert!(reports(&root, std::slice::from_ref(&mapped)).is_empty());
        assert!(
            reports(
                &root,
                &[
                    mapped.clone(),
                    json!({"reason": "build-finished", "success": true})
                ]
            )
            .is_empty()
        );
        let mut unrelated = compiler_message(&root, "E0277", 60);
        unrelated["message"]["children"][0]["spans"][0]["file_name"] = json!("fake.rs");
        assert!(reports(&root, &[mapped.clone(), unrelated, failed.clone()]).is_empty());
        let inaccurate = compiler_message(&root, "E0277", 12);
        assert!(reports(&root, &[mapped.clone(), inaccurate, failed.clone()]).is_empty());
        let mut fatal = compiler_message(&root, "E0277", 11);
        fatal["message"]["level"] = json!("error: internal compiler error");
        assert!(reports(&root, &[mapped, fatal, failed]).is_empty());
    }
}
