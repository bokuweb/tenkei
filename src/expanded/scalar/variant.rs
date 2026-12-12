use super::{Local, Locals, integer, operand, scalar_type};

#[derive(Clone)]
pub(super) struct Variant {
    pub ty: String,
    pub tag: u8,
    payload: Option<(String, String, String)>,
}

impl Variant {
    pub fn parse(text: &str, locals: &Locals) -> Option<Self> {
        let constant = text.strip_prefix("const ");
        let text = constant.unwrap_or(text);
        let (family, rest) = text.split_once("::<")?;
        let (types, constructor) = rest.split_once(">::")?;
        let ty = format!("{family}<{types}>");
        let (first, second) = match family {
            "std::option::Option" if scalar_type(types) => (None, types),
            "std::result::Result" => {
                let (ok, err) = types.split_once(", ")?;
                if !scalar_type(ok) || !scalar_type(err) {
                    return None;
                }
                (Some(ok), err)
            }
            _ => return None,
        };
        if constructor == "None" && first.is_none() {
            return Some(Self {
                ty,
                tag: 0,
                payload: None,
            });
        }
        let (name, value) = constructor.strip_suffix(')')?.split_once('(')?;
        let (tag, field) = match (first, name) {
            (Some(ok), "Ok") => (0, ok),
            (Some(_), "Err") | (None, "Some") => (1, second),
            _ => return None,
        };
        let expr = if constant.is_some() {
            operand(&format!("const {value}"), locals)?
        } else {
            operand(value, locals)?
        };
        if matches!(expr.as_str(), "true" | "false") && field != "bool"
            || integer(&expr).is_some_and(|(_, ty)| ty != field)
        {
            return None;
        }
        Some(Self {
            ty,
            tag,
            payload: Some((name.into(), field.into(), expr)),
        })
    }

    pub fn read(slot: &str, locals: &Locals) -> Option<String> {
        let (base, field) = slot
            .strip_prefix("((")?
            .strip_suffix(')')?
            .split_once(").0: ")?;
        let (local, variant) = base.split_once(" as ")?;
        let Local::Variant(value) = locals.get(local)? else {
            return None;
        };
        let (name, ty, expr) = value.payload.as_ref()?;
        (name == variant && ty == field).then(|| expr.clone())
    }
}

pub(super) fn arguments(text: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    text.split(move |ch| {
        match ch {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ => {}
        }
        ch == ',' && depth == 0
    })
    .map(str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_the_active_payload_with_its_declared_type() {
        let mut locals = Locals::new();
        let variant =
            Variant::parse("const std::result::Result::<bool, u8>::Err(1_u8)", &locals).unwrap();
        locals.insert("_2", Local::Variant(Box::new(variant)));
        assert_eq!(
            Variant::read("((_2 as Err).0: u8)", &locals).as_deref(),
            Some("1_u8")
        );
        for slot in [
            "((_2 as Ok).0: bool)",
            "((_2 as Err).0: u32)",
            "((_2 as Err).1: u8)",
        ] {
            assert!(Variant::read(slot, &locals).is_none());
        }
        for init in [
            "std::option::Option::<bool>::Ok(const true)",
            "const std::result::Result::<bool, u8>::None",
            "const std::result::Result::<bool, u8>::Err(true)",
            "const std::option::Option::<u8>::Some(1_u32)",
            "const std::option::Option::<String>::None",
        ] {
            assert!(Variant::parse(init, &locals).is_none());
        }
    }
}
