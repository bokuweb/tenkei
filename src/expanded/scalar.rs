use std::collections::BTreeMap;

type Locals<'a> = BTreeMap<&'a str, String>;
type Blocks<'a> = BTreeMap<&'a str, Vec<&'a str>>;

fn operand(text: &str, locals: &Locals) -> Option<String> {
    match text {
        "const true" => Some("true".into()),
        "const false" => Some("false".into()),
        _ => locals
            .get(
                text.strip_prefix("copy ")
                    .or_else(|| text.strip_prefix("move "))?,
            )
            .cloned(),
    }
}

fn value(text: &str, locals: &Locals) -> Option<String> {
    if let Some(arg) = text.strip_prefix("Not(").and_then(|s| s.strip_suffix(')')) {
        return Some(format!("!({})", operand(arg, locals)?));
    }
    if let Some((op, args)) = text.split_once('(') {
        let symbol = match op {
            "Gt" => ">",
            "Ge" => ">=",
            "Lt" => "<",
            "Le" => "<=",
            "Eq" => "==",
            "Ne" => "!=",
            "BitAnd" => "&",
            "BitOr" => "|",
            "BitXor" => "^",
            _ => return None,
        };
        let (lhs, rhs) = args.strip_suffix(')')?.split_once(", ")?;
        let left = operand(lhs, locals)?;
        let right = operand(rhs, locals)?;
        return Some(match (symbol, left.as_str(), right.as_str()) {
            ("!=", _, "false") | ("==", _, "true") => left,
            ("!=", "false", _) | ("==", "true", _) => right,
            ("!=", _, "true") | ("==", _, "false") => format!("!({left})"),
            ("!=", "true", _) | ("==", "false", _) => format!("!({right})"),
            _ => format!("({left}) {symbol} ({right})"),
        });
    }
    operand(text, locals)
}

fn expression<'a>(
    blocks: &Blocks<'a>,
    label: &str,
    mut locals: Locals<'a>,
    budget: &mut usize,
) -> Option<String> {
    *budget = budget.checked_sub(1)?;
    let (end, statements) = blocks.get(label)?.split_last()?;
    for line in statements {
        if let Some(slot) = line
            .strip_prefix("StorageLive(")
            .or_else(|| line.strip_prefix("StorageDead("))
        {
            locals.remove(slot.strip_suffix(");")?);
            continue;
        }
        let (slot, rhs) = line.strip_suffix(';')?.split_once(" = ")?;
        let result = value(rhs, &locals)?;
        if result.len() > 8192 || !slot.starts_with('_') {
            return None;
        }
        locals.insert(slot, result);
    }
    if *end == "return;" {
        return locals.remove("_0");
    }
    if let Some(target) = end.strip_prefix("goto -> ") {
        return expression(blocks, target.strip_suffix(';')?, locals, budget);
    }
    let (condition, targets) = end.strip_prefix("switchInt(")?.split_once(") -> [0: ")?;
    let (no, yes) = targets.strip_suffix("];")?.split_once(", otherwise: ")?;
    let test = operand(condition, &locals)?;
    let yes = expression(blocks, yes, locals.clone(), budget)?;
    let no = expression(blocks, no, locals, budget)?;
    Some(format!("if {test} {{ {yes} }} else {{ {no} }}"))
}

pub(super) fn lower(mir: &str, name: &str) -> Option<String> {
    let mut lines = mir.lines().map(str::trim).filter(|s| !s.is_empty());
    let (_, signature) = lines.next()?.split_once('(')?;
    let params = signature.strip_suffix(") -> bool {")?;
    let mut locals = Locals::new();
    let mut args = Vec::new();
    for (i, param) in params.split(", ").enumerate() {
        let (slot, ty) = param.split_once(": ")?;
        if slot != format!("_{}", i + 1)
            || !matches!(
                ty,
                "bool" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
            )
        {
            return None;
        }
        locals.insert(slot, format!("arg{i}"));
        args.push(format!("arg{i}: {ty}"));
    }
    let mut blocks = Blocks::new();
    while let Some(line) = lines.next() {
        if line.starts_with("bb") {
            let label = line.strip_suffix(": {")?;
            let block = lines.by_ref().take_while(|s| *s != "}").collect();
            if blocks.insert(label, block).is_some() {
                return None;
            }
        } else if line != "}"
            && !line.starts_with("let ")
            && !line.starts_with("debug ")
            && !line.starts_with("scope ")
        {
            return None;
        }
    }
    let result = expression(&blocks, "bb0", locals, &mut 128)?;
    Some(format!(
        "pub fn {name}({}) -> bool {{ {result} }}",
        args.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_comparisons_match_the_simplified_compiler_output() {
        let locals = Locals::from([("_1", "arg0".to_owned())]);
        for (op, constant, result) in [
            ("Ne", "false", "arg0"),
            ("Ne", "true", "!(arg0)"),
            ("Eq", "false", "!(arg0)"),
            ("Eq", "true", "arg0"),
        ] {
            for args in [
                format!("copy _1, const {constant}"),
                format!("const {constant}, copy _1"),
            ] {
                assert_eq!(value(&format!("{op}({args})"), &locals).unwrap(), result);
            }
        }
    }

    #[test]
    fn reject_residual_calls_loops_and_unknown_operations() {
        for instructions in [
            "_0 = adapter::available(copy _1) -> [return: bb1, unwind continue];",
            "goto -> bb0;",
            "_0 = unsupported(copy _1);\nreturn;",
            "_0 = copy _2;\nreturn;",
            "assert(copy _1, \"failed\") -> [success: bb1, unwind continue];",
        ] {
            let mir = format!("fn rule(_1: bool) -> bool {{\nbb0: {{\n{instructions}\n}}\n}}");
            assert!(lower(&mir, "rule").is_none());
        }
    }

    #[test]
    fn distinguish_reversed_branches_and_changed_operands() {
        let mir = "fn rule(_1: u32, _2: u32) -> bool {
            let mut _0: bool;
            let mut _3: bool;
            bb0: {
                _3 = Gt(copy _1, copy _2);
                switchInt(move _3) -> [0: bb2, otherwise: bb1];
            }
            bb1: {
                _0 = const true;
                return;
            }
            bb2: {
                _0 = const false;
                return;
            }
        }";
        let original = lower(mir, "rule").unwrap();
        assert!(original.contains("if (arg0) > (arg1) { true } else { false }"));
        for modified in [
            mir.replace("0: bb2, otherwise: bb1", "0: bb1, otherwise: bb2"),
            mir.replace("Gt(", "Ge("),
            mir.replace("copy _1, copy _2", "copy _2, copy _1"),
        ] {
            assert_ne!(lower(&modified, "rule").unwrap(), original);
        }
    }
}
