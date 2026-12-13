use super::{Libraries, Local, Locals, Record, Variant, scalar_type};

#[derive(Clone, Copy, Default)]
pub(crate) enum Observation<'a> {
    #[default]
    Return,
    Changed(&'a str),
    Delta {
        field: &'a str,
        amount: i128,
        nonzero: bool,
    },
}

#[derive(Default)]
pub(crate) struct Inputs {
    pub(in crate::expanded) selected: Option<String>,
    pub parameters: Vec<Parameter>,
    pub predicates: Vec<String>,
    pub original: Vec<String>,
    pub change: Option<Change>,
}

pub(crate) struct Parameter {
    pub name: String,
    pub ty: String,
    pub nonzero: bool,
}

impl Parameter {
    pub fn subject_type(&self) -> &str {
        if self.nonzero { "bool" } else { &self.ty }
    }
}

pub(crate) struct Change {
    pub index: usize,
    pub path: String,
    pub delta: Option<i128>,
    pub(super) before: String,
}

impl Change {
    fn read<'a>(
        libraries: &Libraries,
        locals: &'a Locals,
        index: usize,
        path: &str,
    ) -> Option<&'a str> {
        let slot = format!("_{}", index.checked_add(1)?);
        let Local::BorrowedRecord {
            record,
            mutable: true,
        } = locals.get(slot.as_str())?
        else {
            return None;
        };
        record.scalar_field(libraries, path)
    }

    pub(super) fn bind(libraries: &Libraries, locals: &Locals, selector: &str) -> Option<Self> {
        let (arg, path) = selector.split_once('.')?;
        let index = arg.parse::<usize>().ok()?;
        if arg != index.to_string() {
            return None;
        }
        let before = Self::read(libraries, locals, index, path)?;
        Some(Self {
            index,
            delta: None,
            path: path.into(),
            before: before.into(),
        })
    }

    pub(super) fn predicate(&self, libraries: &Libraries, locals: &Locals) -> Option<Local> {
        let after = Self::read(libraries, locals, self.index, &self.path)?;
        let before = &self.before;
        Some(Local::Scalar(match after {
            _ if after == before => "false".into(),
            "false" => before.clone(),
            "true" => super::negate(before),
            _ => format!("({before}) != ({after})"),
        }))
    }
}

pub(super) struct Choice<'a> {
    pub slot: &'a str,
    pub test: String,
    pub yes: Local,
    pub no: Local,
}

impl Inputs {
    pub(super) fn observe(
        &mut self,
        libraries: &Libraries,
        locals: &Locals,
        observation: Observation,
    ) -> Result<Option<Change>, &'static str> {
        match observation {
            Observation::Return => Ok(None),
            Observation::Changed(field) => Change::bind(libraries, locals, field)
                .map(Some)
                .ok_or("--changed requires a public scalar field of a mutable record argument"),
            Observation::Delta {
                field,
                amount,
                nonzero,
            } => {
                let mut change = Change::bind(libraries, locals, field).ok_or(
                    "--delta requires a public integer field of a mutable record argument",
                )?;
                let parameter = self
                    .parameters
                    .iter_mut()
                    .find(|p| p.name == change.before)
                    .ok_or("missing integer input")?;
                let range = super::integer_range(&parameter.ty)
                    .ok_or("--delta requires an integer field")?;
                if amount.unsigned_abs() >= range.end.abs_diff(range.start) {
                    return Err("--delta exceeds the field's range of differences");
                }
                parameter.nonzero = nonzero;
                change.delta = Some(amount);
                Ok(Some(change))
            }
        }
    }

    pub(super) fn scalar(&mut self, ty: &str) -> String {
        let name = format!("arg{}", self.parameters.len());
        self.parameters.push(Parameter {
            name: name.clone(),
            ty: ty.into(),
            nonzero: false,
        });
        name
    }

    pub(super) fn bind<'a>(
        &mut self,
        libraries: &Libraries,
        locals: &mut Locals<'a>,
        choices: &mut Vec<Choice<'a>>,
        slot: &'a str,
        ty: &str,
    ) -> Option<()> {
        if scalar_type(ty) {
            let arg = self.scalar(ty);
            self.original.push(arg.clone());
            locals.insert(slot, Local::Scalar(arg));
        } else if let Some((family, types)) = ty.strip_suffix('>').and_then(|t| t.split_once('<'))
            && matches!(family, "std::option::Option" | "std::result::Result")
        {
            let (value_ty, error_ty) = match family {
                "std::option::Option" if scalar_type(types) => (types, None),
                "std::result::Result" => {
                    let (ok, err) = types.split_once(", ")?;
                    if !scalar_type(ok) || !scalar_type(err) {
                        return None;
                    }
                    (ok, Some(err))
                }
                _ => return None,
            };
            let value = self.scalar(value_ty);
            let test = self.scalar("bool");
            let (yes, no, expr) = if let Some(err) = error_ty {
                let error = if err == value_ty {
                    value.clone()
                } else {
                    self.scalar(err)
                };
                (
                    Variant::input(ty, "Err", err, &error, 1),
                    Variant::input(ty, "Ok", value_ty, &value, 0),
                    format!("if {test} {{ Err({error}) }} else {{ Ok({value}) }}"),
                )
            } else {
                (
                    Variant::none(ty.into()),
                    Variant::input(ty, "Some", value_ty, &value, 1),
                    format!("if {test} {{ None }} else {{ Some({value}) }}"),
                )
            };
            self.original.push(expr);
            choices.push(Choice {
                slot,
                test,
                yes: Local::Variant(Box::new(yes)),
                no: Local::Variant(Box::new(no)),
            });
        } else {
            let (prefix, kind) = if let Some(kind) = ty.strip_prefix("&mut ") {
                ("&mut ", kind)
            } else if let Some(kind) = ty.strip_prefix('&') {
                ("&", kind)
            } else {
                ("", ty)
            };
            let (record, expr) = Record::input(kind, libraries, self, 0)?;
            self.original.push(format!("{prefix}{expr}"));
            let value = if prefix.is_empty() {
                Local::Record(record)
            } else {
                Local::BorrowedRecord {
                    record,
                    mutable: prefix == "&mut ",
                }
            };
            locals.insert(slot, value);
        }
        Some(())
    }
}

fn allowed(expr: &syn::Expr, params: &[Parameter]) -> bool {
    use syn::{BinOp, Expr, Lit, UnOp};
    match expr {
        Expr::Path(p) => {
            p.qself.is_none()
                && p.path
                    .get_ident()
                    .is_some_and(|id| params.iter().any(|param| id == param.name.as_str()))
        }
        Expr::Lit(literal) => matches!(literal.lit, Lit::Int(_) | Lit::Bool(_)),
        Expr::Paren(group) => allowed(&group.expr, params),
        Expr::Unary(u) => match u.op {
            UnOp::Not(_) => allowed(&u.expr, params),
            UnOp::Neg(_) => matches!(&*u.expr, Expr::Lit(v) if matches!(v.lit, Lit::Int(_))),
            _ => false,
        },
        Expr::Binary(b) => {
            matches!(
                b.op,
                BinOp::Eq(_)
                    | BinOp::Ne(_)
                    | BinOp::Lt(_)
                    | BinOp::Le(_)
                    | BinOp::Gt(_)
                    | BinOp::Ge(_)
                    | BinOp::And(_)
                    | BinOp::Or(_)
            ) && allowed(&b.left, params)
                && allowed(&b.right, params)
        }
        _ => false,
    }
}

impl Inputs {
    pub(super) fn set_predicates(&mut self, predicates: &[String]) -> Result<(), &'static str> {
        for text in predicates {
            if !text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_ ()!<>=&|-".contains(c))
                || !syn::parse_str::<syn::Expr>(text)
                    .is_ok_and(|expr| allowed(&expr, &self.parameters))
            {
                return Err(
                    "expected a predicate over flattened argN inputs, comparisons and Boolean operators",
                );
            }
        }
        self.predicates = predicates.to_vec();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicates_can_only_read_flattened_parameters() {
        let mut inputs = Inputs::default();
        inputs.scalar("i64");
        inputs.scalar("bool");
        inputs
            .set_predicates(&["(arg0 >= -2) && !arg1".into(), "arg0 != 0 || arg1".into()])
            .unwrap();
        for invalid in [
            "",
            "arg2",
            "arg1 = true",
            "panic!()",
            "arg0 += 1",
            "arg0 / 0 > 1",
            "arg1 //",
            "{ true }",
            "output",
            "state.ready",
            "arg1; return",
        ] {
            assert!(
                inputs.set_predicates(&[invalid.into()]).is_err(),
                "{invalid}"
            );
        }
    }
}
