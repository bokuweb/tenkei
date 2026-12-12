use super::{Libraries, Local, Locals, Record, Variant, scalar_type};

#[derive(Default)]
pub(crate) struct Inputs {
    pub parameters: Vec<String>,
    pub original: Vec<String>,
    pub change: Option<Change>,
}

pub(crate) struct Change {
    pub index: usize,
    pub path: String,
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
    pub(super) fn scalar(&mut self, ty: &str) -> String {
        let name = format!("arg{}", self.parameters.len());
        self.parameters.push(format!("{name}: {ty}"));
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
        } else if let Some((family, types)) = ty.strip_suffix('>').and_then(|t| t.split_once('<')) {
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
