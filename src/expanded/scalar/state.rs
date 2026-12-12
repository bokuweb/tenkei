use super::{Libraries, Local, Locals, operand, place, scalar_type};

#[derive(Clone, PartialEq)]
pub(super) struct Record {
    pub ty: String,
    fields: Vec<(String, Field)>,
}

#[derive(Clone, PartialEq)]
enum Field {
    Scalar(String),
    Nested(Record),
}

impl Record {
    pub(super) fn assume(&mut self, test: &str, value: bool) {
        for (ty, field) in &mut self.fields {
            match field {
                Field::Nested(child) => child.assume(test, value),
                Field::Scalar(expr) if ty == "bool" && expr == test => *expr = value.to_string(),
                _ => {}
            }
        }
    }

    pub(super) fn scalar_field(&self, libraries: &Libraries, path: &str) -> Option<&str> {
        let (name, rest) = path
            .split_once('.')
            .map_or((path, None), |(n, r)| (n, Some(r)));
        let syn::Fields::Named(fields) = libraries.fields(&self.ty)? else {
            return None;
        };
        let index = fields
            .named
            .iter()
            .position(|f| f.ident.as_ref().is_some_and(|i| i == name))?;
        match (&self.fields.get(index)?.1, rest) {
            (Field::Scalar(value), None) => Some(value),
            (Field::Nested(record), Some(rest)) => record.scalar_field(libraries, rest),
            _ => None,
        }
    }

    pub(super) fn input(
        ty: &str,
        libraries: &Libraries,
        inputs: &mut super::Inputs,
        depth: usize,
    ) -> Option<(Self, String)> {
        if depth >= 24 {
            return None;
        }
        let (constructor, declared) = libraries.input_record(ty)?;
        let mut fields = Vec::new();
        let mut values = Vec::new();
        for field in &declared.named {
            let name = field.ident.as_ref()?;
            let kind = libraries.field_type(ty, field)?;
            let (value, expr) = if scalar_type(&kind) {
                let arg = inputs.scalar(&kind);
                (Field::Scalar(arg.clone()), arg)
            } else {
                let (record, expr) = Self::input(&kind, libraries, inputs, depth + 1)?;
                (Field::Nested(record), expr)
            };
            fields.push((kind, value));
            values.push(format!("{name}: {expr}"));
        }
        let expr = format!("original::{constructor} {{ {} }}", values.join(", "));
        Some((
            Self {
                ty: ty.into(),
                fields,
            },
            expr,
        ))
    }

    pub(super) fn new(input: &str, locals: &Locals, libraries: &Libraries) -> Option<Self> {
        let Some((ty, values)) = input.strip_suffix(" }").and_then(|s| s.split_once(" { ")) else {
            return matches!(libraries.fields(input)?, syn::Fields::Unit).then(|| Self {
                ty: input.into(),
                fields: Vec::new(),
            });
        };
        let canonical = ty.replacen("::<", "<", 1);
        let ty = canonical.as_str();
        let syn::Fields::Named(declared) = libraries.fields(ty)? else {
            return None;
        };
        let mut initializers = values.split(", ");
        let mut fields = Vec::new();
        for field in &declared.named {
            let (name, expr) = initializers.next()?.split_once(": ")?;
            let kind = libraries.field_type(ty, field)?;
            if field.ident.as_ref()? != name {
                return None;
            }
            let value = if scalar_type(&kind) {
                Field::Scalar(operand(expr, locals)?)
            } else {
                let Local::Record(nested) = locals.get(place(expr)?)? else {
                    return None;
                };
                if nested.ty != kind {
                    return None;
                }
                Field::Nested(nested.clone())
            };
            fields.push((kind, value));
        }
        if initializers.next().is_some() {
            return None;
        }
        Some(Self {
            ty: ty.into(),
            fields,
        })
    }
}

pub(super) struct FieldPath<'a> {
    base: &'a str,
    deref: bool,
    fields: Vec<(usize, &'a str)>,
}

impl<'a> FieldPath<'a> {
    pub fn parse(mut slot: &'a str) -> Option<Self> {
        let mut fields = Vec::new();
        while slot.starts_with('(') && !slot.starts_with("(*") {
            let (base, projection) = slot
                .strip_prefix('(')?
                .strip_suffix(')')?
                .rsplit_once('.')?;
            let (index, ty) = projection.split_once(": ")?;
            fields.push((index.parse().ok()?, ty));
            slot = base;
        }
        fields.reverse();
        let (base, deref) = if let Some(slot) = slot.strip_prefix("(*") {
            (slot.strip_suffix(')')?, true)
        } else {
            (slot, false)
        };
        Some(Self {
            base,
            deref,
            fields,
        })
    }

    fn base_record<'b>(&self, locals: &'b Locals) -> Option<&'b Record> {
        match (self.deref, locals.get(self.base)?) {
            (false, Local::Record(record)) | (true, Local::BorrowedRecord { record, .. }) => {
                Some(record)
            }
            _ => None,
        }
    }

    pub fn borrow<'b>(&self, locals: &'b Locals) -> Option<&'b Record> {
        let mut record = self.base_record(locals)?;
        for &(index, ty) in &self.fields {
            let (kind, Field::Nested(child)) = record.fields.get(index)? else {
                return None;
            };
            if kind != ty {
                return None;
            }
            record = child;
        }
        Some(record)
    }

    pub fn read(&self, locals: &Locals) -> Option<String> {
        let mut record = self.base_record(locals)?;
        let mut iter = self.fields.iter().peekable();
        while let Some(&(index, ty)) = iter.next() {
            let (kind, value) = record.fields.get(index)?;
            if kind != ty {
                return None;
            }
            match value {
                Field::Scalar(expr) if iter.peek().is_none() => return Some(expr.clone()),
                Field::Nested(child) => record = child,
                _ => return None,
            }
        }
        None
    }

    pub fn write(&self, locals: &mut Locals, expr: String) -> Option<()> {
        let mut record = match (self.deref, locals.get_mut(self.base)?) {
            (false, Local::Record(record))
            | (
                true,
                Local::BorrowedRecord {
                    record,
                    mutable: true,
                },
            ) => record,
            _ => return None,
        };
        let mut iter = self.fields.iter().peekable();
        while let Some(&(index, ty)) = iter.next() {
            let (kind, value) = record.fields.get_mut(index)?;
            if kind != ty {
                return None;
            }
            match value {
                Field::Scalar(slot) if iter.peek().is_none() => {
                    *slot = expr;
                    return Some(());
                }
                Field::Nested(child) => record = child,
                _ => return None,
            }
        }
        None
    }
}

pub(super) type Updates = std::collections::BTreeMap<String, Record>;

pub(super) enum Outcome {
    Return(Local, Updates),
    Split(String, Box<Outcome>, Box<Outcome>),
}

impl Outcome {
    pub fn branch(test: String, yes: Self, no: Self) -> Self {
        Self::Split(test, Box::new(yes), Box::new(no))
    }

    pub fn simplify_change(&mut self, before: &str) {
        fn visit(outcome: &mut Outcome, before: &str, inverse: &str, known: Option<bool>) {
            match outcome {
                Outcome::Split(test, yes, no) => {
                    let fact = if test == before {
                        Some(true)
                    } else if test == inverse {
                        Some(false)
                    } else {
                        None
                    };
                    visit(yes, before, inverse, fact.or(known));
                    visit(no, before, inverse, fact.map(|b| !b).or(known));
                }
                Outcome::Return(Local::Scalar(value), _) => {
                    if let Some(bit) = known {
                        if value == before {
                            *value = bit.to_string();
                        } else if value == inverse {
                            *value = (!bit).to_string();
                        }
                    }
                }
                _ => {}
            }
        }
        visit(self, before, &super::negate(before), None);
    }

    pub fn finish(self, ty: &str, merge: bool) -> Option<Self> {
        match self {
            Self::Return(value, state) => value.matches(ty).then_some(Self::Return(value, state)),
            Self::Split(test, yes, no) => {
                let yes = yes.finish(ty, merge)?;
                let no = no.finish(ty, merge)?;
                Some(match (yes, no) {
                    (Self::Return(Local::Scalar(a), sa), Self::Return(Local::Scalar(b), sb))
                        if merge && ty == "bool" && sa == sb =>
                    {
                        let value = select(test, a, b);
                        if value.len() > 8192 {
                            return None;
                        }
                        Self::Return(Local::Scalar(value), sa)
                    }
                    (yes, no) => Self::branch(test, yes, no),
                })
            }
        }
    }

    pub fn resume(self, next: &mut impl FnMut(Local, Updates) -> Option<Self>) -> Option<Self> {
        match self {
            Self::Return(value, state) => next(value, state),
            Self::Split(test, yes, no) => {
                Some(Self::branch(test, yes.resume(next)?, no.resume(next)?))
            }
        }
    }
}

fn select(test: String, yes: String, no: String) -> String {
    if yes == no {
        return yes;
    }
    if yes == "false" && no == "true" {
        return super::negate(&test);
    }
    if (yes == "true" || yes == test) && (no == "false" || no == test) {
        return test;
    }
    if let Some(inner) = test.strip_prefix("!(").and_then(|s| s.strip_suffix(')')) {
        return format!("if {inner} {{ {no} }} else {{ {yes} }}");
    }
    format!("if {test} {{ {yes} }} else {{ {no} }}")
}
