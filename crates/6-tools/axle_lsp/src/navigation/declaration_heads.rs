//! Where the head of a function, a method or a constructor is written, and which
//! variant a path names.
//!
//! The AST records no place for a method: its [`HirFunction`] carries the span of
//! the whole class. Its body does sit at the method, so the head is found by reading
//! the tokens back from there.
//!
//! Entry: a function of the program. Exit: the span of its name, or `None`; never
//! the class span, which would hand every method the place and the doc of its class.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirEnumVariant, HirFunction, HirTypeDef};

use axle_lexer::{SpannedToken, Token};

use super::type_refs;
use super::unit_view::UnitView;

impl<'a> UnitView<'a> {
    /// The enum and the variant `expr` names: `State::Open`, or `Shape::Disc(2)` that
    /// carries a payload.
    pub(crate) fn variant_named_by(&self, expr: &HirExpr) -> Option<(TypeId, &'a HirEnumVariant)> {
        match &expr.kind {
            HirExprKind::ScopedPath { namespace, name } => {
                let mut variants = self.variants_of(*namespace)?.iter();
                Some((*namespace, variants.find(|variant| variant.name == *name)?))
            }
            HirExprKind::EnumCtor {
                enum_ty,
                variant_index,
                ..
            } => {
                let variants = self.variants_of(*enum_ty)?;
                Some((*enum_ty, variants.get(variant_index.index())?))
            }
            _ => None,
        }
    }

    fn variants_of(&self, id: TypeId) -> Option<&'a [HirEnumVariant]> {
        match self.hir.try_type_def(id)? {
            HirTypeDef::Enum { variants, .. } => Some(variants),
            HirTypeDef::Class { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// The span to look for the declaration of `f` from: the name of a method, the
    /// stamped span of a free function.
    pub(crate) fn function_head(&self, f: &HirFunction) -> Option<Span> {
        match f.kind {
            HirFunctionKind::Method { .. } | HirFunctionKind::StaticMethod { .. } => {
                self.method_name_span_before_body(f)
            }
            HirFunctionKind::Free
            | HirFunctionKind::Constructor { .. }
            | HirFunctionKind::Destructor { .. } => Some(f.span),
        }
    }

    /// Where the doc above `f` is looked for from.
    pub(crate) fn documented_from(&self, f: &HirFunction) -> Option<Span> {
        match f.kind {
            HirFunctionKind::Constructor { class, .. } => self.constructor_head(f, class),
            HirFunctionKind::Free
            | HirFunctionKind::Method { .. }
            | HirFunctionKind::StaticMethod { .. }
            | HirFunctionKind::Destructor { .. } => self.function_head(f),
        }
    }

    /// The name of `class` at the head of `constructor`. `None` for the one the
    /// compiler wrote, which has no head.
    pub(crate) fn constructor_head(
        &self,
        constructor: &HirFunction,
        class: TypeId,
    ) -> Option<Span> {
        let class = type_refs::type_short_name(self.hir, class)?;
        self.head_tokens(constructor)
            .windows(3)
            .rev()
            .find_map(|tokens| match tokens {
                [before, name, open] => {
                    let is_class = matches!(&name.token, Token::Identifier(n) if *n == class);
                    let is_head = open.token == Token::LParen && before.token != Token::New;
                    (is_class && is_head).then_some(name.span)
                }
                _ => None,
            })
    }

    /// The name in the `fn <name>` head of `method`: the nearest one before its
    /// body, because methods do not nest. `None` when that head spells another
    /// name, which is a method written without a body.
    fn method_name_span_before_body(&self, method: &HirFunction) -> Option<Span> {
        let (name, span) = self.head_tokens(method).windows(2).rev().find_map(|pair| {
            match (&pair[0].token, &pair[1].token) {
                (Token::Fn, Token::Identifier(name)) => Some((name, pair[1].span)),
                _ => None,
            }
        })?;
        (name.as_str() == method.member_name()).then_some(span)
    }

    /// The tokens between the start of the class of `member` and its body.
    fn head_tokens(&self, member: &HirFunction) -> &'a [SpannedToken] {
        let body = member.body.span;
        let class_start = match member.span.source() == body.source() {
            true => member.span.start(),
            false => 0,
        };
        let before = self.tokens_before(body.source(), body.start());
        let first = before.partition_point(|token| token.span.start() < class_start);
        before.get(first..).unwrap_or_default()
    }
}
