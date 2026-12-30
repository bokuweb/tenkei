use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast_visit::VisitJs;
use oxc_span::GetSpan;
use serde::Serialize;
use std::ops::Range;
use wasm_bindgen::prelude::*;

#[derive(Default)]
struct Sites(Vec<(usize, &'static str)>);

impl<'a> VisitJs<'a> for Sites {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        let count = match kind {
            AstKind::BinaryExpression(_) | AstKind::LogicalExpression(_) => true,
            AstKind::UnaryExpression(node) => node.operator.as_str() == "!",
            _ => false,
        };
        if count {
            let span = kind.span();
            self.0
                .push((span.start as usize, "(__tenkeiGapEvaluation(),("));
            self.0.push((span.end as usize, "))"));
        }
    }
}

#[wasm_bindgen(js_name = instrumentOracleWork)]
pub fn instrument_oracle_work(file: &str, source: &str) -> Result<String, JsError> {
    if source.contains("__tenkeiGapEvaluation") {
        return Err(JsError::new("Reserved work counter name in source"));
    }
    let allocator = Allocator::default();
    let parsed = super::gaps::parse_source(&allocator, file, source, false)?;
    let mut sites = Sites::default();
    sites.visit_program(&parsed.program);
    sites.0.sort_by_key(|&(index, _)| index);
    Ok(insert(source, sites.0))
}

fn insert(source: &str, edits: impl IntoIterator<Item = (usize, impl AsRef<str>)>) -> String {
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for (index, text) in edits {
        result.push_str(&source[cursor..index]);
        result.push_str(text.as_ref());
        cursor = index;
    }
    result.push_str(&source[cursor..]);
    result
}

/// Function bodies in braces. Code outside them, such as a parameter default
/// or an expression arrow, belongs to the enclosing body or the module.
#[derive(Default)]
struct Bodies(Vec<(Range<usize>, usize)>);

impl<'a> VisitJs<'a> for Bodies {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        if let AstKind::FunctionBody(body) = kind {
            let span = body.span.start as usize..body.span.end as usize;
            // A statement before a directive would turn the directive off.
            let entry = body
                .directives
                .last()
                .map_or(span.start + 1, |last| last.span.end as usize);
            self.0.push((span, entry));
        }
    }
}

#[derive(Serialize)]
struct Reach {
    source: String,
    bodies: Vec<Range<usize>>,
}

/// Report which function bodies a run enters, so that a mutant in a body no
/// run enters needs no further run. Each body first calls the recorder with its
/// index, and the module calls it with -1 when it ends. The call throws where
/// the recorder is missing, such as in another realm. The run then fails, and
/// a failed run shows nothing about reach.
#[wasm_bindgen(js_name = instrumentOracleReach)]
pub fn instrument_oracle_reach(file: &str, source: &str) -> Result<String, JsError> {
    let allocator = Allocator::default();
    let parsed = super::gaps::parse_source(&allocator, file, source, false)?;
    let mut bodies = Bodies::default();
    bodies.visit_program(&parsed.program);
    bodies.0.sort_by_key(|&(_, entry)| entry);
    let calls = bodies.0.iter().enumerate();
    let mut source = insert(
        source,
        calls.map(|(i, &(_, entry))| (entry, format!(";globalThis.__tenkeiReach({i});"))),
    );
    source.push_str("\n;globalThis.__tenkeiReach(-1);");
    let bodies = bodies.0.into_iter().map(|(span, _)| span).collect();
    Ok(serde_json::to_string(&Reach { source, bodies })?)
}
