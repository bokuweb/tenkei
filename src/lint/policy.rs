use super::{Diagnostic, Level};
use std::{collections::BTreeMap, error::Error, fs, io::ErrorKind};

pub(super) const ORACLE: &[&str] = &[
    "no-disabled",
    "no-unit-test",
    "oracle-property-only",
    "replayable-seed",
    "no-oracle-disable",
];
pub(super) const PRODUCTION: &[&str] = &["probe-form", "no-oracle-disable"];
pub(super) const MODEL: &[&str] = &["pure-model"];
pub(super) const TYPES: &[&str] = &[
    "domain-constructor",
    "domain-derive",
    "domain-impl",
    "domain-primitive",
    "domain-private-field",
];
pub(super) const DESIGN: &[&str] = &[
    "domain-async",
    "domain-erased-error",
    "domain-impure",
    "domain-multiple-options",
    "domain-mutable-access",
    "domain-mutation-before-error",
    "domain-primitive-alias",
    "domain-primitive-argument",
    "domain-public-field",
    "domain-public-setter",
    "domain-state-option",
    "domain-string-error",
    "domain-unchecked-try-from",
    "domain-transition-bypass",
    "domain-swappable-arguments",
    "domain-validation-discarded",
    "domain-optional-collection",
    "domain-untyped-event",
];
pub(super) const DEPS: &[&str] = &["domain-dependency"];
pub(super) const CLIPPY: &[&str] = &["domain-wildcard"];
const COMMENTS: &[&str] = &["unknown-rule", "unused-ignore"];

fn known(rule: &str) -> bool {
    [
        ORACLE, PRODUCTION, MODEL, TYPES, DESIGN, DEPS, CLIPPY, COMMENTS,
    ]
    .iter()
    .any(|group| group.contains(&rule))
}

struct Directive {
    rule: String,
    column: usize,
    used: bool,
}

#[derive(Default)]
pub(super) struct Policy {
    levels: BTreeMap<String, Option<Level>>,
    // Merge all targets before deciding whether an exclusion was necessary.
    directives: BTreeMap<String, BTreeMap<usize, Directive>>,
}

impl Policy {
    pub(super) fn load() -> Result<Self, Box<dyn Error>> {
        let mut policy = Self::default();
        let text = match fs::read_to_string("tenkei.toml") {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(policy),
            Err(e) => return Err(format!("tenkei.toml: {e}").into()),
        };
        let doc = toml_edit::Document::parse(text).map_err(|e| format!("tenkei.toml: {e}"))?;
        let Some(lint) = doc.as_table().get("lint") else {
            return Ok(policy);
        };
        let lint = lint
            .as_table_like()
            .ok_or("tenkei.toml: expected [lint] table")?;
        let Some(rules) = lint.get("rules") else {
            return Ok(policy);
        };
        for (rule, value) in rules
            .as_table_like()
            .ok_or("tenkei.toml: expected [lint.rules] table")?
            .iter()
        {
            if !known(rule) {
                return Err(format!("tenkei.toml: unknown lint rule '{rule}'").into());
            }
            let level = match value.as_str() {
                Some("deny") => Some(Level::Error),
                Some("warn") => Some(Level::Warning),
                Some("off") => None,
                _ => {
                    return Err(
                        format!("tenkei.toml: expected deny, warn or off for {rule}").into(),
                    );
                }
            };
            policy.levels.insert(rule.to_owned(), level);
        }
        Ok(policy)
    }

    pub(super) fn enabled(&self, rule: &str) -> bool {
        !matches!(self.levels.get(rule), Some(None))
    }

    pub(super) fn scan(&mut self, file: &str, source: &str, group: &[&str]) {
        if !source.contains("tenkei-ignore") {
            return;
        }
        let mut record = |line: usize, column: usize, comment: &str| {
            let mut words = comment.split_whitespace();
            if words.next() != Some("tenkei-ignore") {
                return;
            }
            let rule = words.next().unwrap_or_default();
            if known(rule)
                && ((!group.contains(&rule) && !COMMENTS.contains(&rule)) || !self.enabled(rule))
            {
                return;
            }
            self.directives.entry(file.to_owned()).or_default().insert(
                line,
                Directive {
                    rule: rule.to_owned(),
                    column,
                    used: false,
                },
            );
        };
        if group == DEPS {
            use toml_parser::{Source, lexer::TokenKind};
            let mut line = 1;
            for token in Source::new(source).lex() {
                let start = token.span().start();
                let text = &source[start..token.span().end()];
                if token.kind() == TokenKind::Comment
                    && let Some(column) = standalone(source, start)
                {
                    record(line, column, &text[1..]);
                }
                line += text.matches('\n').count();
            }
        } else {
            use ra_ap_rustc_lexer::{FrontmatterAllowed, TokenKind, tokenize};
            let (mut offset, mut line) = (0, 1);
            for token in tokenize(source, FrontmatterAllowed::No) {
                let end = offset + token.len as usize;
                let text = &source[offset..end];
                if matches!(token.kind, TokenKind::LineComment { doc_style: None })
                    && let Some(column) = standalone(source, offset)
                {
                    record(line, column, &text[2..]);
                }
                line += text.matches('\n').count();
                offset = end;
            }
        }
    }

    pub(super) fn apply(self, diagnostics: &mut Vec<Diagnostic>) {
        let Self {
            levels,
            mut directives,
        } = self;
        diagnostics.retain(|d| {
            if let Some(ignore) = directives
                .get_mut(&d.file)
                .and_then(|items| items.get_mut(&d.line.saturating_sub(1)))
                && ignore.rule == d.rule
            {
                ignore.used = true;
                return false;
            }
            true
        });
        for (file, mut items) in directives {
            // A diagnostic about a directive can itself be suppressed on the preceding line.
            while let Some((line, ignore)) = items.pop_last() {
                if ignore.used {
                    continue;
                }
                let (rule, message) = if known(&ignore.rule) {
                    (
                        "unused-ignore",
                        format!("No {} diagnostic on the next line", ignore.rule),
                    )
                } else {
                    (
                        "unknown-rule",
                        format!("Unknown tenkei-ignore rule '{}'", ignore.rule),
                    )
                };
                if let Some(previous) = items.get_mut(&(line - 1))
                    && previous.rule == rule
                    && !matches!(levels.get(rule), Some(None))
                {
                    previous.used = true;
                    continue;
                }
                diagnostics.push(Diagnostic {
                    file: file.clone(),
                    line,
                    column: ignore.column,
                    rule,
                    message,
                    level: Level::Warning,
                });
            }
        }
        diagnostics.retain_mut(|d| match levels.get(d.rule) {
            Some(None) => false,
            Some(Some(level)) => {
                d.level = *level;
                true
            }
            None => true,
        });
    }
}

fn standalone(source: &str, start: usize) -> Option<usize> {
    let before = source[..start].rsplit('\n').next()?;
    before.trim().is_empty().then(|| before.chars().count() + 1)
}
