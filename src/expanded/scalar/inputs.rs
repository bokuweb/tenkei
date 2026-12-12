use super::{Libraries, Local, Locals, Record, Variant, scalar_type};

#[derive(Default)]
pub(crate) struct Inputs {
    pub parameters: Vec<String>,
    pub original: Vec<String>,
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
