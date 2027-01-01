//! A parsed module, read through one node type with parents, scopes and definitions.

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, CallExpression, FunctionType, ImportSpecifier, ObjectExpression,
        Program, PropertyKey, VariableDeclarator,
    },
};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Scoping, Semantic, SemanticBuilder};
use oxc_span::{SourceType, Span};
use oxc_syntax::{
    GetNodeId,
    node::NodeId,
    operator::{LogicalOperator, UnaryOperator},
    scope::ScopeId,
    symbol::SymbolId,
};

pub(super) type Node<'a> = AstKind<'a>;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ImportName<'a> {
    Named(&'a str),
    Default,
    Namespace,
}

#[derive(Clone, Copy)]
pub(super) struct Import<'a> {
    pub source: &'a str,
    pub name: ImportName<'a>,
    pub local: &'a str,
    pub span: Span,
}

/// The first declaration of a name.
#[derive(Clone, Copy)]
pub(super) enum Definition<'a> {
    Import(Import<'a>),
    Variable(&'a VariableDeclarator<'a>),
    /// A function that its own name declares.
    Function(Node<'a>),
    Parameter {
        function: Node<'a>,
        /// The position of a parameter that is a plain name.
        index: Option<usize>,
    },
    Other,
}

pub(super) struct Module<'a> {
    pub file: &'a str,
    pub source: &'a str,
    pub program: &'a Program<'a>,
    semantic: Semantic<'a>,
}

impl<'a> Module<'a> {
    pub fn parse(allocator: &'a Allocator, file: &'a str, source: &'a str) -> Result<Self, String> {
        let kind = SourceType::from_path(file).map_err(|error| error.to_string())?;
        let parse = |kind| {
            Parser::new(allocator, source, kind)
                .with_options(ParseOptions {
                    preserve_parens: false,
                    ..ParseOptions::default()
                })
                .parse()
        };
        let mut parsed = parse(kind);
        if !parsed.diagnostics.is_empty() && kind.is_javascript() && !kind.is_jsx() {
            parsed = parse(kind.with_jsx(true));
        }
        if let Some(error) = parsed.diagnostics.first() {
            return Err(format!("{file}: {error}"));
        }
        let program: &'a Program<'a> = allocator.alloc(parsed.program);
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(program)
            .semantic;
        Ok(Self {
            file,
            source,
            program,
            semantic,
        })
    }

    pub fn scoping(&self) -> &Scoping {
        self.semantic.scoping()
    }

    pub fn nodes(&self) -> impl Iterator<Item = Node<'a>> + '_ {
        self.semantic.nodes().iter().map(|node| node.kind())
    }

    pub fn at(&self, id: NodeId) -> Node<'a> {
        self.semantic.nodes().kind(id)
    }

    pub fn node(&self, at: &impl GetNodeId) -> Node<'a> {
        self.semantic.nodes().kind(at.node_id())
    }

    /// The parent, or the program itself for the program.
    pub fn parent(&self, node: Node<'a>) -> Node<'a> {
        self.semantic.nodes().parent_kind(node.node_id())
    }

    /// `node` and everything below it, in source order.
    pub fn descendants(&self, node: Node<'a>) -> impl Iterator<Item = Node<'a>> + '_ {
        let nodes = self.semantic.nodes();
        let root = node.node_id();
        // Ids are in visiting order, so a subtree is one run of them.
        nodes
            .iter_enumerated()
            .skip(root.index())
            .take_while(move |(id, _)| *id == root || nodes.parent_id(*id) >= root)
            .map(|(_, node)| node.kind())
    }

    pub fn text(&self, span: Span) -> &'a str {
        span.source_text(self.source)
    }

    pub fn scope(&self, at: Node<'a>) -> ScopeId {
        self.semantic.nodes().get_node(at.node_id()).scope_id()
    }

    /// The name's binding as seen from `at`.
    pub fn find(&self, at: Node<'a>, name: &str) -> Option<SymbolId> {
        self.scoping().find_binding(self.scope(at), name.into())
    }

    pub fn definition(&self, at: Node<'a>, name: &str) -> Option<Definition<'a>> {
        self.find(at, name).map(|symbol| self.defined(symbol))
    }

    /// The definition of the name that `node` is.
    pub fn definition_of(&self, node: Node<'a>) -> Option<Definition<'a>> {
        self.definition(node, identifier(node)?)
    }

    pub fn defined(&self, symbol: SymbolId) -> Definition<'a> {
        let node = self
            .semantic
            .nodes()
            .kind(self.scoping().symbol_declaration(symbol));
        let import = |name, local, span| {
            let AstKind::ImportDeclaration(declaration) = self.parent(node) else {
                return Definition::Other;
            };
            Definition::Import(Import {
                source: declaration.source.value.as_str().unwrap_or_default(),
                name,
                local,
                span,
            })
        };
        match node {
            AstKind::ImportSpecifier(at) => import(
                ImportName::Named(imported_name(at)),
                at.local.name.as_str(),
                at.span,
            ),
            AstKind::ImportDefaultSpecifier(at) => {
                import(ImportName::Default, at.local.name.as_str(), at.span)
            }
            AstKind::ImportNamespaceSpecifier(at) => {
                import(ImportName::Namespace, at.local.name.as_str(), at.span)
            }
            AstKind::VariableDeclarator(at) => Definition::Variable(at),
            AstKind::Function(_) => Definition::Function(node),
            AstKind::FormalParameter(at) => {
                let list = self.parent(node);
                let function = self.parent(list);
                let (AstKind::FormalParameters(list), true) = (list, is_function(function)) else {
                    return Definition::Other;
                };
                let plain = at.initializer.is_none()
                    && matches!(at.pattern, BindingPattern::BindingIdentifier(_));
                let index = list
                    .items
                    .iter()
                    .position(|item| item.node_id() == at.node_id());
                Definition::Parameter {
                    function,
                    index: index.filter(|_| plain),
                }
            }
            AstKind::FormalParameterRest(_) => {
                let function = self.parent(self.parent(node));
                if is_function(function) {
                    Definition::Parameter {
                        function,
                        index: None,
                    }
                } else {
                    Definition::Other
                }
            }
            _ => Definition::Other,
        }
    }

    /// The initializer of the `const` that `node` names.
    pub fn constant(&self, node: Node<'a>) -> Option<Node<'a>> {
        match self.definition_of(node)? {
            Definition::Variable(at) if matches!(self.parent(self.node(at)), AstKind::VariableDeclaration(list) if list.kind.is_const()) => {
                at.init.as_ref().map(|init| self.node(init))
            }
            _ => None,
        }
    }

    pub fn arguments(&self, call: &'a CallExpression<'a>) -> Vec<Node<'a>> {
        call.arguments
            .iter()
            .map(|argument: &Argument<'a>| self.node(argument))
            .collect()
    }

    /// The operand of a cast or an optional chain.
    pub fn operand(&self, node: Node<'a>) -> Option<Node<'a>> {
        Some(match node {
            AstKind::ChainExpression(at) => self.node(&at.expression),
            AstKind::TSAsExpression(at) => self.node(&at.expression),
            AstKind::TSInstantiationExpression(at) => self.node(&at.expression),
            AstKind::TSNonNullExpression(at) => self.node(&at.expression),
            AstKind::TSSatisfiesExpression(at) => self.node(&at.expression),
            AstKind::TSTypeAssertion(at) => self.node(&at.expression),
            _ => return None,
        })
    }

    /// The expression that the casts around `node` make.
    pub fn outermost_cast(&self, node: Node<'a>) -> Node<'a> {
        let mut outer = node;
        loop {
            let parent = self.parent(outer);
            if self.operand(parent).is_none() {
                return outer;
            }
            outer = parent;
        }
    }

    /// The object and property of a member expression.
    pub fn member(&self, node: Node<'a>) -> Option<Member<'a>> {
        Some(match node {
            AstKind::StaticMemberExpression(at) => Member {
                object: self.node(&at.object),
                name: Some(at.property.name.as_str()),
                computed: None,
            },
            AstKind::ComputedMemberExpression(at) => Member {
                object: self.node(&at.object),
                name: None,
                computed: Some(self.node(&at.expression)),
            },
            AstKind::PrivateFieldExpression(at) => Member {
                object: self.node(&at.object),
                name: None,
                computed: None,
            },
            _ => return None,
        })
    }

    /// The `object.name` that `node` spells, where `object` is an identifier.
    pub fn dotted(&self, node: Node<'a>) -> Option<(&'a str, &'a str)> {
        let member = self.member(node)?;
        Some((identifier(member.object)?, member.word()?))
    }

    /// The value of the property that `object` itself spells as `name`.
    pub fn option(&self, object: &'a ObjectExpression<'a>, name: &str) -> Option<Node<'a>> {
        object
            .properties
            .iter()
            .filter_map(|property| self.property(self.node(property)))
            .find(|(key, _)| *key == Some(name))
            .map(|(_, value)| value)
    }

    /// The literal name and the value of a property of an object expression.
    pub fn property(&self, node: Node<'a>) -> Option<(Option<&'a str>, Node<'a>)> {
        match node {
            AstKind::ObjectProperty(at) => Some((key_name(&at.key), self.node(&at.value))),
            AstKind::ObjectMethodProperty(at) => Some((key_name(&at.key), self.node(&*at.value))),
            _ => None,
        }
    }

    /// The body of a function: a block, or the expression of an arrow function.
    pub fn body(&self, function: Node<'a>) -> Option<Node<'a>> {
        match function {
            AstKind::Function(at) => at.body.as_ref().map(|body| self.node(&**body)),
            AstKind::ArrowFunctionExpression(at) => Some(self.node(&at.body)),
            _ => None,
        }
    }

    /// The function that `node` is, or that a name of this file holds.
    pub fn function(&self, node: Node<'a>) -> Option<Node<'a>> {
        if is_function(node) {
            return Some(node);
        }
        match self.definition_of(node)? {
            Definition::Function(at) => Some(at),
            Definition::Variable(at) => at
                .init
                .as_ref()
                .map(|init| self.node(init))
                .filter(|init| is_function(*init)),
            _ => None,
        }
    }

    /// Whether a function's body is a block with no statement.
    pub fn is_empty_function(&self, node: Node<'a>) -> bool {
        matches!(self.body(node), Some(AstKind::FunctionBody(body))
            if body.statements.is_empty() && body.directives.is_empty())
    }

    /// Whether `node` is `process.env`.
    pub fn is_process_env(&self, node: Node<'a>) -> bool {
        matches!(node, AstKind::StaticMemberExpression(_))
            && self.dotted(node) == Some(("process", "env"))
    }
}

pub(super) struct Member<'a> {
    pub object: Node<'a>,
    name: Option<&'a str>,
    pub computed: Option<Node<'a>>,
}

impl<'a> Member<'a> {
    /// The property that the expression reads, when its text shows it.
    pub fn name(&self) -> Option<&'a str> {
        self.name.or_else(|| match self.computed {
            Some(AstKind::StringLiteral(text)) => text.value.as_str(),
            _ => None,
        })
    }

    /// The property's identifier, in brackets or not.
    pub fn word(&self) -> Option<&'a str> {
        self.name
            .or_else(|| self.computed.and_then(|node| identifier(node)))
    }

    /// The name after a dot.
    pub fn dot(&self) -> Option<&'a str> {
        self.name
    }
}

fn imported_name<'a>(at: &'a ImportSpecifier<'a>) -> &'a str {
    at.imported.name().as_str()
}

pub(super) fn identifier<'a>(node: Node<'a>) -> Option<&'a str> {
    match node {
        AstKind::IdentifierReference(at) => Some(at.name.as_str()),
        _ => None,
    }
}

pub(super) fn key_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(at) => Some(at.name.as_str()),
        PropertyKey::StaticStringLiteral(at) => at.value.as_str(),
        _ => None,
    }
}

pub(super) fn is_function(node: Node<'_>) -> bool {
    match node {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(at) => matches!(
            at.r#type,
            FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
        ),
        _ => false,
    }
}

pub(super) fn is_undefined(node: Node<'_>) -> bool {
    identifier(node) == Some("undefined")
}

/// The text of a string literal, or of a template without substitutions.
pub(super) fn static_text<'a>(node: Node<'a>) -> Option<&'a str> {
    match node {
        AstKind::StringLiteral(at) => at.value.as_str(),
        AstKind::TemplateLiteral(at) => at.single_quasi()?.as_str(),
        _ => None,
    }
}

pub(super) fn is_string_like(node: Node<'_>) -> bool {
    matches!(
        node,
        AstKind::StringLiteral(_) | AstKind::TemplateLiteral(_)
    )
}

/// A number that the source spells, and whether it has no sign.
pub(super) fn number(node: Node<'_>) -> Option<(f64, bool)> {
    match node {
        AstKind::NumericLiteral(at) => Some((at.value, true)),
        AstKind::UnaryExpression(at) if at.operator == UnaryOperator::UnaryNegation => {
            let inner = at.argument.without_parentheses();
            match inner {
                oxc_ast::ast::Expression::NumericLiteral(at) => Some((-at.value, false)),
                oxc_ast::ast::Expression::UnaryExpression(at) => {
                    number(AstKind::UnaryExpression(at)).map(|(value, _)| (-value, false))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// The value that the left side of a logical expression must have for the right to run.
pub(super) fn runs_when(operator: LogicalOperator) -> Option<bool> {
    match operator {
        LogicalOperator::And => Some(true),
        LogicalOperator::Or => Some(false),
        LogicalOperator::Coalesce => None,
    }
}
