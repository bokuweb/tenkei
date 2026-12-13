use super::{Local, Locals, operand, place, scalar_type};

#[derive(Clone)]
pub(super) struct Variant {
    pub ty: String,
    pub tag: u8,
    payload: Option<(String, String, Local)>,
}

impl Variant {
    pub fn input(ty: &str, name: &str, field: &str, arg: &str, tag: u8) -> Self {
        Self {
            ty: ty.into(),
            tag,
            payload: Some((name.into(), field.into(), Local::Scalar(arg.into()))),
        }
    }

    pub fn none(ty: String) -> Self {
        Self {
            ty,
            tag: 0,
            payload: None,
        }
    }

    pub fn parse(text: &str, locals: &Locals) -> Option<Self> {
        let constant = text.strip_prefix("const ");
        let text = constant.unwrap_or(text);
        let (family, rest) = text.split_once("::<")?;
        let (types, constructor) = rest.split_once(">::")?;
        let ty = format!("{family}<{types}>");
        let mut params = arguments(types);
        let first = params.next()?;
        let second = params.next();
        if params.next().is_some() {
            return None;
        }
        let regular = scalar_type(first) || first == "std::convert::Infallible";
        if constructor == "None" && family == "std::option::Option" && regular && second.is_none() {
            return Some(Self::none(ty));
        }
        let (name, value) = constructor.strip_suffix(')')?.split_once('(')?;
        let (tag, field) = match (family, second, name) {
            ("std::option::Option", None, "Some") if scalar_type(first) => (1, first),
            ("std::result::Result", Some(err), "Ok") if scalar_type(first) && scalar_type(err) => {
                (0, first)
            }
            ("std::result::Result", Some(err), "Err") if regular && scalar_type(err) => (1, err),
            ("std::ops::ControlFlow", Some(next), "Continue") if scalar_type(next) => (0, next),
            ("std::ops::ControlFlow", Some(next), "Break") if scalar_type(next) => (1, first),
            _ => return None,
        };
        let expr = if constant.is_some() {
            Local::Scalar(operand(&format!("const {value}"), locals)?)
        } else if let Some(local) = place(value).and_then(|s| locals.get(s)) {
            local.clone()
        } else {
            Local::Scalar(operand(value, locals)?)
        };
        if !expr.matches(field) {
            return None;
        }
        Some(Self {
            ty,
            tag,
            payload: Some((name.into(), field.into(), expr)),
        })
    }

    pub fn read(slot: &str, locals: &Locals) -> Option<Local> {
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
        assert!(
            matches!(Variant::read("((_2 as Err).0: u8)", &locals), Some(Local::Scalar(value)) if value == "1_u8")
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
