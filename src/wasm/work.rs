use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast_visit::VisitJs;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};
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
    let parsed = Parser::new(&allocator, source, SourceType::from_path(file)?).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(JsError::new(&format!("{file}: {error}")));
    }
    let mut sites = Sites::default();
    sites.visit_program(&parsed.program);
    sites.0.sort_by_key(|&(index, _)| index);
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for (index, text) in sites.0 {
        result.push_str(&source[cursor..index]);
        result.push_str(text);
        cursor = index;
    }
    result.push_str(&source[cursor..]);
    Ok(result)
}
