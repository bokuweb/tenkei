use super::calls::{Callee, Libraries};
use std::collections::BTreeMap;

struct Projection<'a> {
    libraries: &'a Libraries,
    callees: &'a mut BTreeMap<String, Callee>,
    budget: usize,
    depth: usize,
    observation: Observation<'a>,
    inputs: Inputs,
    failure: &'static str,
}

mod inputs;
mod state;
pub(super) use inputs::{Inputs, Observation};
mod variant;
use state::{FieldPath, Outcome, Record};
use variant::{Variant, arguments};

pub(super) fn scalar_type(ty: &str) -> bool {
    matches!(
        ty,
        "bool" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
    )
}

#[derive(Clone)]
enum Borrow {
    Shared(Record),
    Mutable(String),
}

impl Borrow {
    fn record<'a>(&'a self, locals: &'a Locals) -> Option<&'a Record> {
        match self {
            Self::Shared(record) => Some(record),
            Self::Mutable(slot) => match locals.get(slot.as_str())? {
                Local::Record(record)
                | Local::BorrowedRecord {
                    record,
                    mutable: true,
                } => Some(record),
                _ => None,
            },
        }
    }
}

#[derive(Clone)]
enum Local {
    Variant(Box<Variant>),
    Tag(u8),
    Scalar(String),
    Function(String),
    Record(Record),
    Reference(Borrow),
    BorrowedRecord { record: Record, mutable: bool },
    Object { receiver: Borrow, interface: String },
}

impl Local {
    fn argument(locals: &Locals, slot: &str) -> Option<Self> {
        Some(match locals.get(slot)? {
            Self::BorrowedRecord { mutable: true, .. } => {
                Self::Reference(Borrow::Mutable(slot.into()))
            }
            Self::BorrowedRecord {
                record,
                mutable: false,
            } => Self::Reference(Borrow::Shared(record.clone())),
            local => local.clone(),
        })
    }

    fn matches(&self, ty: &str) -> bool {
        match self {
            Self::Scalar(value) => {
                scalar_type(ty)
                    && value.len() <= 8192
                    && match value.as_str() {
                        "true" | "false" => ty == "bool",
                        _ => integer(value).is_none_or(|(_, kind)| kind == ty),
                    }
            }
            Self::Variant(value) => value.ty == ty,
            Self::Record(value) => value.ty == ty,
            Self::BorrowedRecord { record, mutable } => {
                ty.strip_prefix(if *mutable { "&mut " } else { "&" }) == Some(&record.ty)
            }
            _ => false,
        }
    }
}

type Locals<'a> = BTreeMap<&'a str, Local>;
type Blocks<'a> = BTreeMap<&'a str, Vec<&'a str>>;

fn place(text: &str) -> Option<&str> {
    text.strip_prefix("copy ")
        .or_else(|| text.strip_prefix("move "))
}

pub(super) fn integer_range(ty: &str) -> Option<std::ops::Range<i128>> {
    if !scalar_type(ty) || ty == "bool" {
        return None;
    }
    let bound = 1_i128 << ty[1..].parse::<u32>().ok()?;
    Some(if ty.starts_with('i') {
        -bound / 2..bound / 2
    } else {
        0..bound
    })
}

fn integer(literal: &str) -> Option<(i128, &str)> {
    let (digits, ty) = literal.split_once('_')?;
    let n = digits.parse::<i128>().ok()?;
    integer_range(ty)?.contains(&n).then_some((n, ty))
}

fn switch_value(bits: u128, ty: &str) -> Option<i128> {
    let range = integer_range(ty)?;
    let modulus = range.end - range.start;
    let value = i128::try_from(bits).ok()?;
    if value >= modulus {
        return None;
    }
    Some(if value >= range.end {
        value - modulus
    } else {
        value
    })
}

fn operand(text: &str, locals: &Locals) -> Option<String> {
    match text {
        "const true" => Some("true".into()),
        "const false" => Some("false".into()),
        _ if text.starts_with("const ") => {
            let literal = text.strip_prefix("const ")?;
            if let Some((ty, limit)) = literal.split_once("::") {
                let range = integer_range(ty)?;
                let value = match limit {
                    "MIN" => range.start,
                    "MAX" => range.end - 1,
                    _ => return None,
                };
                return Some(format!("{value}_{ty}"));
            }
            integer(literal)?;
            Some(literal.to_owned())
        }
        _ => {
            let slot = place(text)?;
            if slot.starts_with('(') {
                if slot.contains(" as ") {
                    let Local::Scalar(value) = Variant::read(slot, locals)? else {
                        return None;
                    };
                    return Some(value);
                }
                return FieldPath::parse(slot)?.read(locals);
            }
            let Local::Scalar(value) = locals.get(slot)? else {
                return None;
            };
            Some(value.clone())
        }
    }
}

fn assignment(rhs: &str, locals: &Locals, libraries: &Libraries) -> Option<Local> {
    if let Some(slot) = rhs
        .strip_prefix("discriminant(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let Local::Variant(value) = locals.get(slot)? else {
            return None;
        };
        return Some(Local::Tag(value.tag));
    }
    if let Some(value) = Variant::parse(rhs, locals) {
        return Some(Local::Variant(Box::new(value)));
    }
    if let Some((path, cast)) = rhs.rsplit_once(" as ")
        && let Some(signature) = cast
            .strip_suffix(" (PointerCoercion(ReifyFnPointer(Safe), Implicit))")
            .or_else(|| cast.strip_suffix(" (PointerCoercion(ReifyFnPointer(Safe), AsCast))"))
    {
        let ty = syn::parse_str::<syn::TypeBareFn>(signature).ok()?;
        if ty.unsafety.is_some() || ty.abi.is_some() {
            return None;
        }
        return Some(Local::Function(path.to_owned()));
    }
    if let Some((input, cast)) = rhs.split_once(" as &") {
        let (mutable, cast) = match cast.strip_prefix("mut ") {
            Some(cast) => (true, cast),
            None => (false, cast),
        };
        let interface = cast
            .strip_prefix("dyn ")?
            .strip_suffix(" (PointerCoercion(Unsize, Implicit))")?;
        let receiver = if let Some(name) = input.strip_prefix("const ") {
            let (ty, init) = libraries.promoted(name)?;
            let record = Record::new(&init, &Locals::new(), libraries)?;
            if record.ty != ty {
                return None;
            }
            Borrow::Shared(record)
        } else {
            let Local::Reference(reference) = Local::argument(locals, place(input)?)? else {
                return None;
            };
            reference
        };
        if mutable != matches!(receiver, Borrow::Mutable(_)) {
            return None;
        }
        return Some(Local::Object {
            receiver,
            interface: interface.into(),
        });
    }
    if let Some(slot) = rhs.strip_prefix("&(*").and_then(|s| s.strip_suffix(')')) {
        return match locals.get(slot)? {
            Local::Object {
                receiver,
                interface,
            } => Some(Local::Object {
                receiver: Borrow::Shared(receiver.record(locals)?.clone()),
                interface: interface.clone(),
            }),
            Local::BorrowedRecord { record, .. } => {
                Some(Local::Reference(Borrow::Shared(record.clone())))
            }
            _ => None,
        };
    }
    if let Some(slot) = rhs.strip_prefix("&mut ") {
        let Local::Record(_) = locals.get(slot)? else {
            return None;
        };
        return Some(Local::Reference(Borrow::Mutable(slot.into())));
    }
    if let Some(slot) = rhs.strip_prefix('&') {
        let record = FieldPath::parse(slot)?.borrow(locals)?;
        return Some(Local::Reference(Borrow::Shared(record.clone())));
    }
    if rhs.contains(" { ") {
        return Record::new(rhs, locals, libraries).map(Local::Record);
    }
    if let Some(slot) = place(rhs) {
        if slot.contains(" as ") {
            return Variant::read(slot, locals);
        }
        if let Some(local) = Local::argument(locals, slot) {
            return Some(local);
        }
        return operand(rhs, locals).map(Local::Scalar);
    }
    let result = value(rhs, locals)?;
    (result.len() <= 8192).then_some(Local::Scalar(result))
}

fn negate(expr: &str) -> String {
    match expr {
        "true" => "false".into(),
        "false" => "true".into(),
        _ => match expr.strip_prefix("!(").and_then(|s| s.strip_suffix(')')) {
            Some(inner) => inner.into(),
            None => format!("!({expr})"),
        },
    }
}

fn value(text: &str, locals: &Locals) -> Option<String> {
    if let Some(arg) = text.strip_prefix("Not(").and_then(|s| s.strip_suffix(')')) {
        return Some(negate(&operand(arg, locals)?));
    }
    if let Some((op, args)) = text.split_once('(') {
        let (lhs, rhs) = args.strip_suffix(')')?.split_once(", ")?;
        if let Some(Local::Tag(tag)) = place(lhs).and_then(|slot| locals.get(slot)) {
            let expected = rhs
                .strip_prefix("const ")?
                .strip_suffix("_isize")?
                .parse::<isize>()
                .ok()?;
            let equal = isize::from(*tag) == expected;
            return match op {
                "Eq" => Some(equal.to_string()),
                "Ne" => Some((!equal).to_string()),
                _ => None,
            };
        }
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
            "Add" => "+",
            "Sub" => "-",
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
            ("!=", _, "true") | ("==", _, "false") => negate(&left),
            ("!=", "true", _) | ("==", "false", _) => negate(&right),
            _ => format!("({left}) {symbol} ({right})"),
        });
    }
    operand(text, locals)
}

fn parameter(index: usize, param: &str) -> Option<(&str, &str)> {
    let (slot, ty) = param.split_once(": ")?;
    (slot == format!("_{}", index + 1)).then_some((slot, ty))
}

impl Inputs {
    fn from_params<'a>(
        params: &'a str,
        libraries: &Libraries,
        observation: Observation,
        locals: &mut Locals<'a>,
        choices: &mut Vec<inputs::Choice<'a>>,
    ) -> Result<Self, &'static str> {
        let mut args = Self::default();
        for (index, param) in arguments(params).filter(|_| !params.is_empty()).enumerate() {
            let (slot, ty) = parameter(index, param).ok_or("invalid MIR parameter")?;
            args.bind(libraries, locals, choices, slot, ty)
                .ok_or("unsupported scalar MIR input")?;
        }
        args.change = args.observe(libraries, locals, observation)?;
        Ok(args)
    }

    pub(super) fn for_synthesis(
        mir: &str,
        libraries: &Libraries,
        observation: Observation,
        nonzero: bool,
        predicates: &[String],
    ) -> Result<Self, &'static str> {
        let params = mir
            .lines()
            .next()
            .and_then(|line| line.split_once('('))
            .and_then(|(_, sig)| sig.strip_suffix(") -> bool {"))
            .ok_or("synthesis requires a Boolean return")?;
        let mut args = Self::from_params(
            params,
            libraries,
            observation,
            &mut Locals::new(),
            &mut Vec::new(),
        )?;
        if nonzero {
            for param in &mut args.parameters {
                param.nonzero = param.ty != "bool";
            }
        }
        if predicates.is_empty() {
            if args.parameters.iter().any(|p| p.subject_type() != "bool") {
                return Err("integer synthesis requires --predicate or --nonzero");
            }
        } else {
            args.set_predicates(predicates)?;
        }
        Ok(args)
    }

    pub(super) fn source(&self, name: &str, result: &str) -> String {
        let parameters: Vec<_> = if self.predicates.is_empty() {
            self.parameters
                .iter()
                .map(|param| format!("{}: {}", param.name, param.subject_type()))
                .collect()
        } else {
            (0..self.predicates.len())
                .map(|i| format!("arg{i}: bool"))
                .collect()
        };
        format!(
            "pub fn {name}({}) -> bool {{ {result} }}",
            parameters.join(", ")
        )
    }
}

impl Projection<'_> {
    fn expression<'a>(
        &mut self,
        current: &str,
        blocks: &Blocks<'a>,
        label: &str,
        mut locals: Locals<'a>,
    ) -> Option<Outcome> {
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
            if let Some(check) = line
                .strip_prefix("assume(")
                .and_then(|s| s.strip_suffix(");"))
            {
                if operand(check, &locals)? != "true" {
                    return None;
                }
                continue;
            }
            let (slot, rhs) = line.strip_suffix(';')?.split_once(" = ")?;
            let result = assignment(rhs, &locals, self.libraries)?;
            if slot.starts_with('(') {
                let Local::Scalar(expr) = result else {
                    return None;
                };
                FieldPath::parse(slot)?.write(&mut locals, expr)?;
                continue;
            }
            if !slot.starts_with('_') {
                return None;
            }
            locals.insert(slot, result);
        }
        if *end == "return;" {
            let value = match &self.inputs.change {
                Some(change) if self.depth == 0 && change.delta.is_none() => {
                    change.predicate(self.libraries, &locals)?
                }
                _ => locals.remove("_0")?,
            };
            let mut state = state::Updates::new();
            if self.depth > 0 {
                for (slot, local) in locals {
                    if let Local::BorrowedRecord {
                        record,
                        mutable: true,
                    } = local
                    {
                        state.insert(slot.into(), record);
                    }
                }
            }
            return Some(Outcome::Return(value, state));
        }
        if let Some(target) = end.strip_prefix("goto -> ") {
            return self.expression(current, blocks, target.strip_suffix(';')?, locals);
        }
        if let Some((call, next)) = end.split_once(" -> [return: ") {
            let next = next.strip_suffix(", unwind continue];")?;
            let (slot, invocation) = call.split_once(" = ")?;
            let (path, inputs) = invocation.strip_suffix(')')?.split_once('(')?;
            let mut inputs = arguments(inputs);
            let mut receiver = None;
            let target;
            let path = if path.starts_with("<dyn ") {
                let Local::Object {
                    receiver: object,
                    interface,
                } = locals.get(place(inputs.next()?)?)?
                else {
                    return None;
                };
                let method = path.strip_prefix(&format!("<dyn {interface} as {interface}>::"))?;
                let ty = &object.record(&locals)?.ty;
                target = format!("<{ty} as {interface}>::{method}");
                receiver = Some(Local::Reference(object.clone()));
                &target
            } else if let Some(slot) = place(path) {
                let Local::Function(target) = locals.get(slot)? else {
                    return None;
                };
                target
            } else {
                path
            };
            let (library, item, mir) = self.libraries.resolve(current, path)?;
            let mut args = Vec::new();
            let mut owners = BTreeMap::new();
            for arg in receiver
                .into_iter()
                .map(Some)
                .chain(inputs.map(|input| assignment(input, &locals, self.libraries)))
            {
                let mut arg = arg?;
                if let Local::Reference(reference) = arg {
                    let record = reference.record(&locals)?.clone();
                    let mutable = matches!(reference, Borrow::Mutable(_));
                    if let Borrow::Mutable(owner) = reference
                        && owners
                            .insert(owner, format!("_{}", args.len() + 1))
                            .is_some()
                    {
                        return None;
                    }
                    arg = Local::BorrowedRecord { record, mutable };
                }
                args.push(arg);
            }
            let key = format!("{library}::{item}");
            if self.depth >= 24 {
                self.failure = "scalar reconstruction exceeded 24 nested calls";
                return None;
            }
            self.depth += 1;
            let result = self.function(&library, mir.decision(), Some(args))?;
            self.depth -= 1;
            self.callees.insert(key, mir);
            return result.resume(&mut |value, mut state| {
                let mut branch = locals.clone();
                for (owner, parameter) in &owners {
                    let (Local::Record(record)
                    | Local::BorrowedRecord {
                        record,
                        mutable: true,
                    }) = branch.get_mut(owner.as_str())?
                    else {
                        return None;
                    };
                    *record = state.remove(parameter)?;
                }
                if !state.is_empty() {
                    return None;
                }
                branch.insert(slot, value);
                self.expression(current, blocks, next, branch)
            });
        }
        let (condition, targets) = end.strip_prefix("switchInt(")?.split_once(") -> [")?;
        let (case, targets) = targets.split_once(": ")?;
        let (no, yes) = targets.strip_suffix("];")?.split_once(", otherwise: ")?;
        if let Some(Local::Tag(tag)) = place(condition).and_then(|s| locals.get(s)) {
            if case != "0" {
                return None;
            }
            let (zero, one) = no.split_once(", 1: ")?;
            return self.expression(current, blocks, if *tag == 0 { zero } else { one }, locals);
        }
        let test = operand(condition, &locals)?;
        let case = case.parse::<u128>().ok()?;
        let constant = match test.as_str() {
            "true" => Some(case != 1),
            "false" => Some(case != 0),
            _ => match integer(&test) {
                Some((n, ty)) => Some(n != switch_value(case, ty)?),
                None => None,
            },
        };
        if let Some(taken) = constant {
            return self.expression(current, blocks, if taken { yes } else { no }, locals);
        }
        let mut positive = locals.clone();
        let integer_input = self
            .inputs
            .parameters
            .iter()
            .find(|p| p.name == test && p.ty != "bool");
        let test = match integer_input {
            Some(param) if case == 0 && param.nonzero => test,
            Some(param) => {
                let literal = format!("{}_{}", switch_value(case, &param.ty)?, param.ty);
                format!("({test}) != ({literal})")
            }
            None if case == 0 => {
                for (branch, value) in [(&mut positive, true), (&mut locals, false)] {
                    for local in branch.values_mut() {
                        match local {
                            Local::Scalar(expr) if expr == &test => *expr = value.to_string(),
                            Local::Record(record)
                            | Local::BorrowedRecord { record, .. }
                            | Local::Reference(Borrow::Shared(record))
                            | Local::Object {
                                receiver: Borrow::Shared(record),
                                ..
                            } => record.assume(&test, value),
                            _ => {}
                        }
                    }
                }
                test
            }
            None => return None,
        };
        let yes = self.expression(current, blocks, yes, positive)?;
        let no = self.expression(current, blocks, no, locals)?;
        Some(Outcome::branch(test, yes, no))
    }

    fn cases<'a>(
        &mut self,
        current: &str,
        blocks: &Blocks<'a>,
        mut locals: Locals<'a>,
        choices: &[inputs::Choice<'a>],
    ) -> Option<Outcome> {
        let Some((choice, rest)) = choices.split_first() else {
            return self.expression(current, blocks, "bb0", locals);
        };
        locals.insert(choice.slot, choice.yes.clone());
        let yes = self.cases(current, blocks, locals.clone(), rest)?;
        locals.insert(choice.slot, choice.no.clone());
        let no = self.cases(current, blocks, locals, rest)?;
        Some(Outcome::branch(choice.test.clone(), yes, no))
    }

    fn function(
        &mut self,
        current: &str,
        mir: &str,
        inputs: Option<Vec<Local>>,
    ) -> Option<Outcome> {
        let mut lines = mir.lines().map(str::trim).filter(|s| !s.is_empty());
        let (_, signature) = lines.next()?.split_once('(')?;
        let (params, output) = signature.strip_suffix(" {")?.split_once(") -> ")?;
        let entry = inputs.is_none();
        if entry && output != "bool" {
            return None;
        }
        let mut locals = Locals::new();
        let mut choices = Vec::new();
        if let Some(values) = inputs {
            let mut values = values.into_iter();
            for (i, param) in arguments(params).enumerate() {
                let (slot, ty) = parameter(i, param)?;
                locals.insert(slot, values.next().filter(|v| v.matches(ty))?);
            }
            if values.next().is_some() {
                return None;
            }
        } else {
            self.inputs = Inputs::from_params(
                params,
                self.libraries,
                self.observation,
                &mut locals,
                &mut choices,
            )
            .map_err(|message| self.failure = message)
            .ok()?;
        }
        if choices.len() > 7 {
            self.failure = "scalar reconstruction exceeded 128 input cases";
            return None;
        }
        let mut blocks = Blocks::new();
        while let Some(line) = lines.next() {
            if let Some((slot, ty)) = line
                .strip_prefix("let mut ")
                .and_then(|s| s.strip_suffix(';'))
                .and_then(|s| s.split_once(": "))
                && ty == "std::option::Option<std::convert::Infallible>"
            {
                locals.insert(slot, Local::Variant(Box::new(Variant::none(ty.into()))));
            } else if line.starts_with("bb") {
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
        let mut result = self.cases(current, &blocks, locals, &choices)?;
        if entry
            && let Some(change) = &self.inputs.change
            && change.delta.is_none()
        {
            result.simplify_change(&change.before);
        }
        result.finish(output, self.depth == 0)
    }
}

pub(super) fn lower(mir: &str, name: &str) -> Option<String> {
    project(
        mir,
        name,
        &Libraries::default(),
        &mut BTreeMap::new(),
        Observation::Return,
    )
    .ok()
    .map(|(source, _)| source)
}

pub(super) fn project(
    mir: &str,
    name: &str,
    libraries: &Libraries,
    callees: &mut BTreeMap<String, Callee>,
    observation: Observation<'_>,
) -> Result<(String, Inputs), &'static str> {
    let mut projection = Projection {
        libraries,
        callees,
        budget: 128,
        depth: 0,
        observation,
        inputs: Inputs::default(),
        failure: "unsupported scalar MIR after inlining",
    };
    let result = projection
        .function(&libraries.root, mir, None)
        .ok_or(projection.failure)?;
    let args = projection.inputs;
    let Outcome::Return(Local::Scalar(result), _) = result else {
        return Err("unresolved mutable state");
    };
    Ok((args.source(name, &result), args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_every_variant_before_combining_the_return_paths() {
        let mir =
            "fn rule(_1: std::option::Option<bool>, _2: std::result::Result<bool, u8>) -> bool {
            bb0: {
                _3 = discriminant(_1);
                switchInt(move _3) -> [0: bb1, 1: bb2, otherwise: bb5];
            }
            bb1: {
                _4 = discriminant(_2);
                switchInt(move _4) -> [0: bb3, 1: bb4, otherwise: bb5];
            }
            bb2: {
                _0 = copy ((_1 as Some).0: bool);
                return;
            }
            bb3: {
                _0 = copy ((_2 as Ok).0: bool);
                return;
            }
            bb4: {
                _0 = Eq(copy ((_2 as Err).0: u8), const 0_u8);
                return;
            }
            bb5: {
                unreachable;
            }
        }";
        let (source, inputs) = project(
            mir,
            "rule",
            &Libraries::default(),
            &mut BTreeMap::new(),
            Observation::Return,
        )
        .unwrap();
        assert_eq!(
            inputs.original,
            [
                "if arg1 { None } else { Some(arg0) }",
                "if arg3 { Err(arg4) } else { Ok(arg2) }"
            ]
        );
        assert!(
            source.ends_with(
                "if arg1 { if arg3 { (arg4) == (0_u8) } else { arg2 } } else { arg0 } }"
            )
        );
        assert!(lower(&mir.replace(" as Err", " as Ok"), "rule").is_none());
    }

    #[test]
    fn reject_more_input_combinations_than_the_block_budget() {
        let params = (1..=8)
            .map(|i| format!("_{i}: std::option::Option<bool>"))
            .collect::<Vec<_>>()
            .join(", ");
        let mir =
            format!("fn rule({params}) -> bool {{\nbb0: {{\n_0 = const true;\nreturn;\n}}\n}}");
        assert!(lower(&mir, "rule").is_none());
    }

    #[test]
    fn compiler_limit_names_match_integer_literals() {
        let locals = Locals::new();
        for (name, literal) in [
            ("i8::MAX", "127_i8"),
            ("i8::MIN", "-128_i8"),
            ("u64::MAX", "18446744073709551615_u64"),
            ("u16::MIN", "0_u16"),
        ] {
            assert_eq!(
                operand(&format!("const {name}"), &locals).as_deref(),
                Some(literal)
            );
        }
        for name in ["bool::MIN", "i32::BITS", "Other::MAX", "usize::MAX"] {
            assert!(operand(&format!("const {name}"), &locals).is_none());
        }
    }

    #[test]
    fn integer_switches_use_the_bits_of_the_scrutinee() {
        assert_eq!(switch_value(255, "i8"), Some(-1));
        assert_eq!(switch_value(255, "u8"), Some(255));
        assert_eq!(switch_value(256, "u8"), None);
        assert_eq!(switch_value(1 << 63, "i64"), Some(i64::MIN as i128));
        assert_eq!(
            switch_value(u64::MAX as u128, "u64"),
            Some(u64::MAX as i128)
        );
    }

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
            "assume(copy _1);\n_0 = const true;\nreturn;",
            "assume(const false);\n_0 = const true;\nreturn;",
            "_0 = unsupported(copy _1);\nreturn;",
            "_0 = copy _2;\nreturn;",
            "assert(copy _1, \"failed\") -> [success: bb1, unwind continue];",
        ] {
            let mir = format!("fn rule(_1: bool) -> bool {{\nbb0: {{\n{instructions}\n}}\n}}");
            assert!(lower(&mir, "rule").is_none());
        }
    }

    #[test]
    fn require_the_residual_tag_to_prove_the_compiler_assumption() {
        let mir = "fn rule(_1: bool) -> bool {
            let mut _2: std::option::Option<std::convert::Infallible>;
            bb0: {
                _3 = discriminant(_2);
                _4 = Eq(copy _3, const 0_isize);
                assume(move _4);
                _0 = copy _1;
                return;
            }
        }";
        assert!(lower(mir, "rule").is_some());
        assert!(lower(&mir.replace("0_isize", "1_isize"), "rule").is_none());
        assert!(lower(&mir.replace("std::convert::Infallible", "bool"), "rule").is_none());
        assert!(lower(&mir.replace("-> bool", "-> u8"), "rule").is_none());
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
