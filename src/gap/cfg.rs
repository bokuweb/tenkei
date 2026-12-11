use std::{
    collections::BTreeSet,
    error::Error,
    io,
    process::{Command, Stdio},
};

use syn::{
    Attribute, Expr, ExprLit, Ident, Lit, LitBool, LitStr, Meta, Token,
    ext::IdentExt,
    parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use super::Options;

type Failure = Box<dyn Error>;

#[derive(Clone, Copy)]
pub(super) enum TargetKind<'a> {
    Library,
    Binary(&'a str),
    TestLibrary,
    IntegrationTest(&'a str),
}

impl TargetKind<'_> {
    fn harness(self) -> bool {
        matches!(self, Self::TestLibrary | Self::IntegrationTest(_))
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct CfgOption {
    name: String,
    value: Option<String>,
}

impl Parse for CfgOption {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = input.call(Ident::parse_any)?.unraw().to_string();
        let value = if input.peek(Token![=]) {
            input.parse::<Token![=]>()?;
            Some(input.parse::<LitStr>()?.value())
        } else {
            None
        };
        Ok(Self { name, value })
    }
}

enum Predicate {
    Literal(bool),
    Option(CfgOption),
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
}

impl Parse for Predicate {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.peek(LitBool) {
            return Ok(Self::Literal(input.parse::<LitBool>()?.value));
        }
        let option: CfgOption = input.parse()?;
        if !input.peek(syn::token::Paren) {
            return Ok(Self::Option(option));
        }
        let inner;
        parenthesized!(inner in input);
        if option.value.is_some() {
            return Err(inner.error("a cfg argument cannot have both a value and a predicate list"));
        }
        let mut predicates: Vec<_> = Punctuated::<Self, Token![,]>::parse_terminated(&inner)?
            .into_iter()
            .collect();
        match option.name.as_str() {
            "all" => Ok(Self::All(predicates)),
            "any" => Ok(Self::Any(predicates)),
            "not" if predicates.len() == 1 => Ok(Self::Not(Box::new(predicates.remove(0)))),
            "not" => Err(inner.error("cfg not() requires exactly one predicate")),
            _ => Err(inner.error("expected cfg all(), any(), or not()")),
        }
    }
}

struct ConditionalAttributes {
    predicate: Predicate,
    attributes: Punctuated<Meta, Token![,]>,
}

impl Parse for ConditionalAttributes {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let predicate = input.parse()?;
        input.parse::<Token![,]>()?;
        let attributes = Punctuated::parse_terminated(input)?;
        Ok(Self {
            predicate,
            attributes,
        })
    }
}

#[derive(Default)]
pub(super) struct ActiveAttributes {
    pub path: Option<String>,
}

#[derive(Default)]
pub(super) struct TargetCfg(BTreeSet<CfgOption>);

impl TargetCfg {
    pub fn load(
        package: &str,
        kind: TargetKind<'_>,
        requires_features: bool,
        options: &Options,
    ) -> Result<Option<Self>, Failure> {
        let mut cargo = Command::new("cargo");
        cargo.args([
            "rustc",
            "--locked",
            "--color",
            "never",
            "--package",
            package,
        ]);
        if kind.harness() {
            cargo.args(["--profile", "test"]);
        } else {
            // Preserve the flags used to build the production dependency of a
            // test without asking Cargo to compile the root as a test harness.
            cargo.args([
                "--config",
                "profile.tenkei-production-probe.inherits=\"test\"",
                "--profile",
                "tenkei-production-probe",
            ]);
        }
        let (label, named) = match kind {
            TargetKind::Library | TargetKind::TestLibrary => {
                cargo.arg("--lib");
                ("library".to_owned(), None)
            }
            TargetKind::Binary(name) => {
                cargo.args(["--bin", name]);
                (format!("binary {name:?}"), Some(name))
            }
            TargetKind::IntegrationTest(name) => {
                cargo.args(["--test", name]);
                (format!("test {name:?}"), Some(name))
            }
        };
        let label = format!("{label} in package {package:?}");
        options.features.apply(&mut cargo);
        options.campaign_seed.apply(&mut cargo);
        let output = cargo
            .args(["--", "--print", "cfg"])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("probe Cargo cfg for {label}: {error}"),
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if let Some(name) = named
                && requires_features
                && output.status.code() == Some(101)
                && stderr.lines().any(|line| {
                    line.starts_with(&format!(
                        "error: target `{name}` in package `{package}` requires the features:"
                    ))
                })
            {
                return Ok(None);
            }
            let hint = if options.package.is_none() && stderr.contains("this feature:") {
                "\nuse --package <Cargo name> to select the package that supplies the feature"
            } else {
                ""
            };
            return Err(format!("probe Cargo cfg for {label}: {}{hint}", stderr.trim()).into());
        }
        let facts = std::str::from_utf8(&output.stdout)?
            .lines()
            .map(syn::parse_str)
            .collect::<syn::Result<BTreeSet<CfgOption>>>()?;
        if kind.harness()
            && !facts.contains(&CfgOption {
                name: "test".into(),
                value: None,
            })
        {
            return Err(format!("Cargo did not report a test cfg for {label}").into());
        }
        Ok(Some(Self(facts)))
    }

    pub fn attributes(&self, attributes: &[Attribute]) -> syn::Result<Option<ActiveAttributes>> {
        let mut active = ActiveAttributes::default();
        for attribute in attributes {
            if !self.apply(&attribute.meta, &mut active)? {
                return Ok(None);
            }
        }
        Ok(Some(active))
    }

    fn apply(&self, meta: &Meta, active: &mut ActiveAttributes) -> syn::Result<bool> {
        if meta.path().is_ident("cfg") {
            let predicate = meta
                .require_list()?
                .parse_args_with(|input: ParseStream<'_>| {
                    let predicate = input.parse::<Predicate>()?;
                    if input.peek(Token![,]) {
                        input.parse::<Token![,]>()?;
                    }
                    Ok(predicate)
                })?;
            return Ok(self.matches(&predicate));
        }

        if meta.path().is_ident("cfg_attr") {
            let conditional: ConditionalAttributes = meta.require_list()?.parse_args()?;
            if self.matches(&conditional.predicate) {
                for generated in conditional.attributes {
                    if !self.apply(&generated, active)? {
                        return Ok(false);
                    }
                }
            }
        } else if meta.path().is_ident("path") {
            let Expr::Lit(ExprLit {
                lit: Lit::Str(path),
                ..
            }) = &meta.require_name_value()?.value
            else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "expected a string module path",
                ));
            };
            active.path.get_or_insert_with(|| path.value());
        }
        Ok(true)
    }

    fn matches(&self, predicate: &Predicate) -> bool {
        match predicate {
            Predicate::Literal(value) => *value,
            Predicate::Option(option) => self.0.contains(option),
            Predicate::All(predicates) => predicates.iter().all(|item| self.matches(item)),
            Predicate::Any(predicates) => predicates.iter().any(|item| self.matches(item)),
            Predicate::Not(inner) => !self.matches(inner),
        }
    }
}
