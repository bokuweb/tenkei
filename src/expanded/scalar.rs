use super::calls::Libraries;
use std::collections::BTreeMap;

struct Projection<'a> {
    libraries: &'a Libraries,
    callees: &'a mut BTreeMap<String, String>,
    budget: usize,
    active: Vec<String>,
}

#[derive(Clone)]
enum Local {
    Scalar(String),
    Function(String),
    Object { promoted: String, interface: String },
}

type Locals<'a> = BTreeMap<&'a str, Local>;
type Blocks<'a> = BTreeMap<&'a str, Vec<&'a str>>;

fn place(text: &str) -> Option<&str> {
    text.strip_prefix("copy ")
        .or_else(|| text.strip_prefix("move "))
}

fn operand(text: &str, locals: &Locals) -> Option<String> {
    match text {
        "const true" => Some("true".into()),
        "const false" => Some("false".into()),
        _ => match locals.get(place(text)?)? {
            Local::Scalar(expr) => Some(expr.clone()),
            Local::Function(_) | Local::Object { .. } => None,
        },
    }
}

fn assignment(rhs: &str, locals: &Locals) -> Option<Local> {
    if let Some(slot) = place(rhs) {
        return locals.get(slot).cloned();
    }
    if let Some((path, cast)) = rhs.split_once(" as fn(") {
        if cast.ends_with(" (PointerCoercion(ReifyFnPointer(Safe), Implicit))")
            || cast.ends_with(" (PointerCoercion(ReifyFnPointer(Safe), AsCast))")
        {
            return Some(Local::Function(path.to_owned()));
        }
        return None;
    }
    if let Some((promoted, cast)) = rhs.split_once(" as &dyn ") {
        return Some(Local::Object {
            promoted: promoted.strip_prefix("const ")?.to_owned(),
            interface: cast
                .strip_suffix(" (PointerCoercion(Unsize, Implicit))")?
                .to_owned(),
        });
    }
    let result = value(rhs, locals)?;
    (result.len() <= 8192).then_some(Local::Scalar(result))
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

impl Projection<'_> {
    fn expression<'a>(
        &mut self,
        current: &str,
        blocks: &Blocks<'a>,
        label: &str,
        mut locals: Locals<'a>,
    ) -> Option<String> {
        self.budget = self.budget.checked_sub(1)?;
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
            let result = assignment(rhs, &locals)?;
            if !slot.starts_with('_') {
                return None;
            }
            locals.insert(slot, result);
        }
        if *end == "return;" {
            return match locals.remove("_0")? {
                Local::Scalar(expr) => Some(expr),
                Local::Function(_) | Local::Object { .. } => None,
            };
        }
        if let Some(target) = end.strip_prefix("goto -> ") {
            return self.expression(current, blocks, target.strip_suffix(';')?, locals);
        }
        if let Some((call, next)) = end.split_once(" -> [return: ") {
            let next = next.strip_suffix(", unwind continue];")?;
            let (slot, invocation) = call.split_once(" = ")?;
            let (path, inputs) = invocation.strip_suffix(')')?.split_once('(')?;
            let mut inputs = inputs.split(", ");
            let (library, item, mir, receiver) = if path.starts_with("<dyn ") {
                let Local::Object {
                    promoted,
                    interface,
                } = locals.get(place(inputs.next()?)?)?
                else {
                    return None;
                };
                let method = path.strip_prefix(&format!("<dyn {interface} as {interface}>::"))?;
                let (item, receiver, mir) = self
                    .libraries
                    .method(current, promoted, interface, method)?;
                (current.to_owned(), item, mir, Some(receiver))
            } else {
                let target = if let Some(slot) = place(path) {
                    let Local::Function(target) = locals.get(slot)? else {
                        return None;
                    };
                    target
                } else {
                    path
                };
                let (library, item, mir) = self.libraries.resolve(current, target)?;
                (library, item, mir, None)
            };
            let args = inputs
                .map(|input| operand(input, &locals))
                .collect::<Option<Vec<_>>>()?;
            let key = format!("{library}::{item}");
            if self.active.contains(&key) || self.active.len() >= 24 {
                return None;
            }
            self.active.push(key.clone());
            let (_, result) = self.function(&library, &mir, Some(args), receiver.as_deref())?;
            self.active.pop();
            self.callees.insert(key, mir);
            if result.len() > 8192 {
                return None;
            }
            locals.insert(slot, Local::Scalar(result));
            return self.expression(current, blocks, next, locals);
        }
        let (condition, targets) = end.strip_prefix("switchInt(")?.split_once(") -> [0: ")?;
        let (no, yes) = targets.strip_suffix("];")?.split_once(", otherwise: ")?;
        let test = operand(condition, &locals)?;
        let yes = self.expression(current, blocks, yes, locals.clone())?;
        let no = self.expression(current, blocks, no, locals)?;
        Some(format!("if {test} {{ {yes} }} else {{ {no} }}"))
    }

    fn function(
        &mut self,
        current: &str,
        mir: &str,
        inputs: Option<Vec<String>>,
        receiver: Option<&str>,
    ) -> Option<(Vec<String>, String)> {
        let mut lines = mir.lines().map(str::trim).filter(|s| !s.is_empty());
        let (_, signature) = lines.next()?.split_once('(')?;
        let params = signature.strip_suffix(") -> bool {")?;
        let mut locals = Locals::new();
        let mut args = Vec::new();
        for (i, param) in params.split(", ").enumerate() {
            let (slot, ty) = param.split_once(": ")?;
            if i == 0 && receiver == Some(ty) && slot == "_1" {
                continue;
            }
            if slot != format!("_{}", i + 1)
                || !matches!(
                    ty,
                    "bool" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
                )
            {
                return None;
            }
            let arg = match &inputs {
                Some(values) => values.get(args.len())?.clone(),
                None => format!("arg{i}"),
            };
            locals.insert(slot, Local::Scalar(arg));
            args.push(format!("arg{i}: {ty}"));
        }
        if inputs.is_some_and(|values| values.len() != args.len()) {
            return None;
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
        let result = self.expression(current, &blocks, "bb0", locals)?;
        Some((args, result))
    }
}

pub(super) fn lower(mir: &str, name: &str) -> Option<String> {
    project(mir, name, &Libraries::default(), &mut BTreeMap::new())
}

pub(super) fn project(
    mir: &str,
    name: &str,
    libraries: &Libraries,
    callees: &mut BTreeMap<String, String>,
) -> Option<String> {
    let mut projection = Projection {
        libraries,
        callees,
        budget: 128,
        active: Vec::new(),
    };
    let (args, result) = projection.function(&libraries.root, mir, None, None)?;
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
        let locals = Locals::from([("_1", Local::Scalar("arg0".to_owned()))]);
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
    fn reject_unresolved_calls_loops_and_unknown_operations() {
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
