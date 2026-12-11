use syn::{
    Attribute, Block, Expr, ExprArray, ExprCall, ExprMatch, ExprMethodCall, ExprStruct, ExprTuple,
    FieldsNamed, FieldsUnnamed, File, FnArg, ImplItem, Item, ItemImpl, ItemMod, ItemTrait,
    Signature, Stmt, TraitItem,
    punctuated::Punctuated,
    spanned::Spanned,
    visit::Visit,
    visit_mut::{self, VisitMut},
};

use crate::gap::cfg::TargetCfg;

pub(super) fn is_conditional(file: &File) -> bool {
    #[derive(Default)]
    struct Conditional(bool);

    impl<'ast> Visit<'ast> for Conditional {
        fn visit_attribute(&mut self, attribute: &'ast Attribute) {
            self.0 |= attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr");
        }
    }

    let mut conditional = Conditional::default();
    conditional.visit_file(file);
    conditional.0
}

pub(super) fn prune(
    file: &mut File,
    cfg: &TargetCfg,
) -> syn::Result<Option<Vec<proc_macro2::Span>>> {
    if cfg.attributes(&file.attrs)?.is_none() {
        return Ok(None);
    }
    let mut active = Active {
        cfg,
        error: None,
        inactive: Vec::new(),
    };
    active.items(&mut file.items);
    active.error.map_or(Ok(Some(active.inactive)), Err)
}

struct Active<'a> {
    cfg: &'a TargetCfg,
    error: Option<syn::Error>,
    inactive: Vec<proc_macro2::Span>,
}

impl Active<'_> {
    fn keep(&mut self, attributes: &[Attribute], span: proc_macro2::Span) -> bool {
        match self.cfg.attributes(attributes) {
            Ok(Some(_)) => true,
            Ok(None) => {
                self.inactive.push(span);
                false
            }
            Err(error) => {
                self.error.get_or_insert(error);
                false
            }
        }
    }

    fn items(&mut self, items: &mut Vec<Item>) {
        items.retain(|item| self.keep(item_attributes(item), item.span()));
        for item in items {
            self.visit_item_mut(item);
        }
    }
}

impl VisitMut for Active<'_> {
    fn visit_item_mod_mut(&mut self, item: &mut ItemMod) {
        if let Some((_, items)) = &mut item.content {
            self.items(items);
        }
    }

    fn visit_item_impl_mut(&mut self, item: &mut ItemImpl) {
        item.items.retain(|item| {
            self.keep(
                match item {
                    ImplItem::Const(item) => &item.attrs,
                    ImplItem::Fn(item) => &item.attrs,
                    ImplItem::Macro(item) => &item.attrs,
                    ImplItem::Type(item) => &item.attrs,
                    _ => &[],
                },
                item.span(),
            )
        });
        visit_mut::visit_item_impl_mut(self, item);
    }

    fn visit_item_trait_mut(&mut self, item: &mut ItemTrait) {
        item.items.retain(|item| {
            self.keep(
                match item {
                    TraitItem::Const(item) => &item.attrs,
                    TraitItem::Fn(item) => &item.attrs,
                    TraitItem::Macro(item) => &item.attrs,
                    TraitItem::Type(item) => &item.attrs,
                    _ => &[],
                },
                item.span(),
            )
        });
        visit_mut::visit_item_trait_mut(self, item);
    }

    fn visit_signature_mut(&mut self, signature: &mut Signature) {
        prune_list(&mut signature.inputs, |argument| {
            let attributes = match argument {
                FnArg::Receiver(receiver) => &receiver.attrs,
                FnArg::Typed(argument) => &argument.attrs,
            };
            self.keep(attributes, argument.span())
        });
        visit_mut::visit_signature_mut(self, signature);
    }

    fn visit_fields_named_mut(&mut self, fields: &mut FieldsNamed) {
        prune_list(&mut fields.named, |field| {
            self.keep(&field.attrs, field.span())
        });
        visit_mut::visit_fields_named_mut(self, fields);
    }

    fn visit_fields_unnamed_mut(&mut self, fields: &mut FieldsUnnamed) {
        prune_list(&mut fields.unnamed, |field| {
            self.keep(&field.attrs, field.span())
        });
        visit_mut::visit_fields_unnamed_mut(self, fields);
    }

    fn visit_expr_match_mut(&mut self, expression: &mut ExprMatch) {
        expression
            .arms
            .retain(|arm| self.keep(&arm.attrs, arm.span()));
        visit_mut::visit_expr_match_mut(self, expression);
    }

    fn visit_expr_struct_mut(&mut self, expression: &mut ExprStruct) {
        prune_list(&mut expression.fields, |field| {
            self.keep(&field.attrs, field.span())
        });
        visit_mut::visit_expr_struct_mut(self, expression);
    }

    fn visit_expr_array_mut(&mut self, expression: &mut ExprArray) {
        prune_list(&mut expression.elems, |item| {
            self.keep(expression_attributes(item), item.span())
        });
        visit_mut::visit_expr_array_mut(self, expression);
    }

    fn visit_expr_tuple_mut(&mut self, expression: &mut ExprTuple) {
        prune_list(&mut expression.elems, |item| {
            self.keep(expression_attributes(item), item.span())
        });
        visit_mut::visit_expr_tuple_mut(self, expression);
    }

    fn visit_expr_call_mut(&mut self, expression: &mut ExprCall) {
        prune_list(&mut expression.args, |item| {
            self.keep(expression_attributes(item), item.span())
        });
        visit_mut::visit_expr_call_mut(self, expression);
    }

    fn visit_expr_method_call_mut(&mut self, expression: &mut ExprMethodCall) {
        prune_list(&mut expression.args, |item| {
            self.keep(expression_attributes(item), item.span())
        });
        visit_mut::visit_expr_method_call_mut(self, expression);
    }

    fn visit_block_mut(&mut self, block: &mut Block) {
        block.stmts.retain(|stmt| {
            self.keep(
                match stmt {
                    Stmt::Item(item) => item_attributes(item),
                    Stmt::Local(local) => &local.attrs,
                    Stmt::Macro(mac) => &mac.attrs,
                    Stmt::Expr(expression, _) => expression_attributes(expression),
                },
                stmt.span(),
            )
        });
        visit_mut::visit_block_mut(self, block);
    }
}

fn prune_list<T, P: Default>(items: &mut Punctuated<T, P>, keep: impl FnMut(&T) -> bool) {
    *items = std::mem::take(items).into_iter().filter(keep).collect();
}

fn expression_attributes(expression: &Expr) -> &[Attribute] {
    macro_rules! variants {
        ($($variant:ident),+ $(,)?) => {
            match expression {
                $( Expr::$variant(node) => &node.attrs, )+
                _ => &[],
            }
        };
    }
    variants![
        Array, Assign, Async, Await, Binary, Block, Break, Call, Cast, Closure, Const, Continue,
        Field, ForLoop, Group, If, Index, Infer, Let, Lit, Loop, Macro, Match, MethodCall, Paren,
        Path, Range, RawAddr, Reference, Repeat, Return, Struct, Try, TryBlock, Tuple, Unary,
        Unsafe, While, Yield,
    ]
}

fn item_attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::ExternCrate(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::ForeignMod(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        _ => &[],
    }
}
