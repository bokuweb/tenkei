use super::calls::Libraries;
use std::collections::BTreeMap;

struct Projection<'a> {
    libraries: &'a Libraries,
    callees: &'a mut BTreeMap<String, String>,
    budget: usize,
    depth: usize,
    failure: &'static str,
}

#[derive(Clone)]
struct Record {
    ty: String,
    fields: Vec<(String, String)>,
}

fn scalar_type(ty: &str) -> bool {
    matches!(
        ty,
        "bool" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
    )
}

impl Record {
    fn new(input: &str, locals: &Locals, libraries: &Libraries) -> Option<Self> {
        let Some((ty, values)) = input.strip_suffix(" }").and_then(|s| s.split_once(" { ")) else {
            return matches!(libraries.fields(input)?, syn::Fields::Unit).then(|| Self {
                ty: input.into(),
                fields: Vec::new(),
            });
        };
        let syn::Fields::Named(declared) = libraries.fields(ty)? else {
            return None;
        };
        let mut initializers = values.split(", ");
        let mut fields = Vec::new();
        for field in &declared.named {
            let (name, expr) = initializers.next()?.split_once(": ")?;
            let syn::Type::Path(path) = &field.ty else {
                return None;
            };
            let kind = path.path.get_ident()?.to_string();
            if field.ident.as_ref()? != name || !scalar_type(&kind) {
                return None;
            }
            fields.push((kind, operand(expr, locals)?));
        }
        if initializers.next().is_some() {
            return None;
        }
        Some(Self {
            ty: ty.into(),
            fields,
        })
    }

    fn field(&self, projection: &str) -> Option<String> {
        let (index, ty) = projection.split_once(": ")?;
        let (kind, expr) = self.fields.get(index.parse::<usize>().ok()?)?;
        (kind == ty).then(|| expr.clone())
    }
}

#[derive(Clone)]
enum Local {
    Scalar(String),
    Function(String),
    Record(Record),
    Shared(Record),
    Object { receiver: Record, interface: String },
}

type Locals<'a> = BTreeMap<&'a str, Local>;
type Blocks<'a> = BTreeMap<&'a str, Vec<&'a str>>;

fn place(text: &str) -> Option<&str> {
    text.strip_prefix("copy ")
        .or_else(|| text.strip_prefix("move "))
}

fn integer(literal: &str) -> Option<(i128, &str)> {
    let (digits, ty) = literal.split_once('_')?;
    if !scalar_type(ty) || ty == "bool" {
        return None;
    }
    let n = digits.parse::<i128>().ok()?;
    let width = ty[1..].parse::<u32>().ok()?;
    let bound = 1_i128 << width;
    let range = if ty.starts_with('i') {
        -bound / 2..bound / 2
    } else {
        0..bound
    };
    range.contains(&n).then_some((n, ty))
}

fn operand(text: &str, locals: &Locals) -> Option<String> {
    match text {
        "const true" => Some("true".into()),
        "const false" => Some("false".into()),
        _ if text.starts_with("const ") => {
            let literal = text.strip_prefix("const ")?;
            integer(literal)?;
            Some(literal.to_owned())
        }
        _ => {
            let slot = place(text)?;
            if let Some(field) = slot.strip_prefix("((*").and_then(|s| s.strip_suffix(')')) {
                let (base, index) = field.split_once(").")?;
                let Local::Shared(record) = locals.get(base)? else {
                    return None;
                };
                return record.field(index);
            }
            let Local::Scalar(value) = locals.get(slot)? else {
                return None;
            };
            Some(value.clone())
        }
    }
}

fn assignment(rhs: &str, locals: &Locals, libraries: &Libraries) -> Option<Local> {
    if let Some((path, cast)) = rhs.split_once(" as fn(") {
        if cast.ends_with(" (PointerCoercion(ReifyFnPointer(Safe), Implicit))")
            || cast.ends_with(" (PointerCoercion(ReifyFnPointer(Safe), AsCast))")
        {
            return Some(Local::Function(path.to_owned()));
        }
        return None;
    }
    if let Some((input, cast)) = rhs.split_once(" as &dyn ") {
        let receiver = if let Some(name) = input.strip_prefix("const ") {
            let (ty, init) = libraries.promoted(name)?;
            let record = Record::new(&init, &Locals::new(), libraries)?;
            if record.ty != ty {
                return None;
            }
            record
        } else {
            let Local::Shared(record) = locals.get(place(input)?)? else {
                return None;
            };
            record.clone()
        };
        return Some(Local::Object {
            receiver,
            interface: cast
                .strip_suffix(" (PointerCoercion(Unsize, Implicit))")?
                .to_owned(),
        });
    }
    if let Some(slot) = rhs.strip_prefix('&') {
        let Local::Record(record) = locals.get(slot)? else {
            return None;
        };
        return Some(Local::Shared(record.clone()));
    }
    if rhs.contains(" { ") {
        return Record::new(rhs, locals, libraries).map(Local::Record);
    }
    if let Some(slot) = place(rhs) {
        if let Some(local) = locals.get(slot) {
            return Some(local.clone());
        }
        return operand(rhs, locals).map(Local::Scalar);
    }
    let result = value(rhs, locals)?;
    (result.len() <= 8192).then_some(Local::Scalar(result))
}

fn value(text: &str, locals: &Locals) -> Option<String> {
    if let Some(arg) = text.strip_prefix("Not(").and_then(|s| s.strip_suffix(')')) {
        let inner = operand(arg, locals)?;
        return Some(match inner.as_str() {
            "true" => "false".into(),
            "false" => "true".into(),
            _ => format!("!({inner})"),
        });
    }
    if let Some((op, args)) = text.split_once('(') {
        let (lhs, rhs) = args.strip_suffix(')')?.split_once(", ")?;
        let left = operand(lhs, locals)?;
        let right = operand(rhs, locals)?;
        if let (Some((a, ty)), Some((b, other))) = (integer(&left), integer(&right)) {
            if ty != other {
                return None;
            }
            if matches!(op, "Add" | "Sub") {
                let n = if op == "Add" { a + b } else { a - b };
                let result = format!("{n}_{ty}");
                integer(&result)?;
                return Some(result);
            }
            return Some(
                match op {
                    "Gt" => a > b,
                    "Ge" => a >= b,
                    "Lt" => a < b,
                    "Le" => a <= b,
                    "Eq" => a == b,
                    "Ne" => a != b,
                    _ => return None,
                }
                .to_string(),
            );
        }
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
        if self.budget == 0 {
            self.failure = "scalar reconstruction exceeded 128 block visits";
            return None;
        }
        self.budget -= 1;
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
            let result = assignment(rhs, &locals, self.libraries)?;
            if !slot.starts_with('_') {
                return None;
            }
            locals.insert(slot, result);
        }
        if *end == "return;" {
            return match locals.remove("_0")? {
                Local::Scalar(expr) => Some(expr),
                _ => None,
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
                    receiver,
                    interface,
                } = locals.get(place(inputs.next()?)?)?
                else {
                    return None;
                };
                let method = path.strip_prefix(&format!("<dyn {interface} as {interface}>::"))?;
                let (item, mir) =
                    self.libraries
                        .method(current, &receiver.ty, interface, method)?;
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
            if self.depth >= 24 {
                self.failure = "scalar reconstruction exceeded 24 nested calls";
                return None;
            }
            self.depth += 1;
            let (_, result) = self.function(&library, &mir, Some(args), receiver)?;
            self.depth -= 1;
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
        let constant = match test.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => integer(&test).map(|(n, _)| n != 0),
        };
        if let Some(taken) = constant {
            return self.expression(current, blocks, if taken { yes } else { no }, locals);
        }
        let mut positive = locals.clone();
        if let Some(slot) = place(condition)
            && matches!(locals.get(slot), Some(Local::Scalar(_)))
        {
            positive.insert(slot, Local::Scalar("true".into()));
            locals.insert(slot, Local::Scalar("false".into()));
        }
        let yes = self.expression(current, blocks, yes, positive)?;
        let no = self.expression(current, blocks, no, locals)?;
        if yes == no {
            return Some(yes);
        }
        if (yes == "true" || yes == test) && (no == "false" || no == test) {
            return Some(test);
        }
        if let Some(inner) = test.strip_prefix("!(").and_then(|s| s.strip_suffix(')')) {
            return Some(format!("if {inner} {{ {no} }} else {{ {yes} }}"));
        }
        Some(format!("if {test} {{ {yes} }} else {{ {no} }}"))
    }

    fn function(
        &mut self,
        current: &str,
        mir: &str,
        inputs: Option<Vec<String>>,
        receiver: Option<&Record>,
    ) -> Option<(Vec<String>, String)> {
        let mut lines = mir.lines().map(str::trim).filter(|s| !s.is_empty());
        let (_, signature) = lines.next()?.split_once('(')?;
        let params = signature.strip_suffix(") -> bool {")?;
        let mut locals = Locals::new();
        let mut args = Vec::new();
        for (i, param) in params.split(", ").enumerate() {
            let (slot, ty) = param.split_once(": ")?;
            if slot != format!("_{}", i + 1) {
                return None;
            }
            if i == 0
                && let Some(record) = receiver
            {
                if ty.strip_prefix('&')? != record.ty {
                    return None;
                }
                locals.insert(slot, Local::Shared(record.clone()));
                continue;
            }
            if !scalar_type(ty) {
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
    project(mir, name, &Libraries::default(), &mut BTreeMap::new()).ok()
}

pub(super) fn project(
    mir: &str,
    name: &str,
    libraries: &Libraries,
    callees: &mut BTreeMap<String, String>,
) -> Result<String, &'static str> {
    let mut projection = Projection {
        libraries,
        callees,
        budget: 128,
        depth: 0,
        failure: "unsupported scalar MIR after inlining",
    };
    let (args, result) = projection
        .function(&libraries.root, mir, None, None)
        .ok_or(projection.failure)?;
    Ok(format!(
        "pub fn {name}({}) -> bool {{ {result} }}",
        args.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_fields_preserve_their_integer_types() {
        let locals = Locals::new();
        assert_eq!(
            value("Gt(const 42_u32, const 0_u32)", &locals).as_deref(),
            Some("true")
        );
        assert_eq!(
            value("Lt(const -128_i8, const 127_i8)", &locals).as_deref(),
            Some("true")
        );
        for pair in [
            "256_u8, const 0_u8",
            "-1_u16, const 0_u16",
            "1_u64, const 1_i64",
        ] {
            assert!(value(&format!("Eq(const {pair})"), &locals).is_none());
        }
    }

    #[test]
    fn counters_must_stay_in_range() {
        let locals = Locals::new();
        assert_eq!(
            value("Sub(const 2_u8, const 1_u8)", &locals).as_deref(),
            Some("1_u8")
        );
        for op in [
            "Add(const 255_u8, const 1_u8)",
            "Sub(const 0_u8, const 1_u8)",
            "Sub(const -128_i8, const 1_i8)",
        ] {
            assert!(value(op, &locals).is_none());
        }
    }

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
        assert!(original.contains("(arg0) > (arg1)"));
        for modified in [
            mir.replace("0: bb2, otherwise: bb1", "0: bb1, otherwise: bb2"),
            mir.replace("Gt(", "Ge("),
            mir.replace("copy _1, copy _2", "copy _2, copy _1"),
        ] {
            assert_ne!(lower(&modified, "rule").unwrap(), original);
        }
    }
}
