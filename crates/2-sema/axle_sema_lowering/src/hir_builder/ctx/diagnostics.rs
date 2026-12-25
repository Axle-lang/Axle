//! The diagnostic door of [`LowerCtx`] — where an error enters the sink, and
//! where a type becomes text a user reads.
//!
//! Pipeline role: lowering reports by accumulating [`SemanticError`] values
//! rather than by aborting (CONV-020), so every rejection site needs both
//! halves — a way to push, and a way to render the types it is talking about.
//!
//! Entry invariant: a type reaches a message through
//! [`axle_hir::pretty::pretty_type`] and never through `{:?}` (CONV-009), so the
//! user sees `Point` and not `HeapOwned(User(TypeId(3)))`. The canonical
//! renderers live in `axle_hir::pretty` so the late-pass checkers, which hold no
//! `&LowerCtx`, format identically.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::pretty;

use super::lower_ctx::LowerCtx;
use crate::error::TraitGrant;
use crate::hir_builder::expr;
use crate::SemanticError;

impl LowerCtx {
    /// Push an error onto the sink without aborting.
    pub(crate) fn err(&mut self, e: SemanticError) {
        self.errors.push(e);
    }

    /// Look up a type by name, emitting `E0014` on miss and returning
    /// `None`. Callers that must keep lowering despite a miss wrap
    /// the expression in `ctx.make_error(span, HirType::Error)` —
    /// never synthesise a `TypeId::new(0)` sentinel. `TypeId(0)` is
    /// reserved for the pre-seeded primitive types in `axle_hir`, so
    /// minting it as a fallback aliases unrelated values onto the
    /// same type slot and lets the silent mismatch reach codegen.
    pub(crate) fn lookup_type_or_err(&mut self, name: &str, span: Span) -> Option<TypeId> {
        match self.naming.ids.lookup_type(name) {
            Some(id) => Some(id),
            None => {
                let unknown = self.naming.ids.undefined_type(name, span);
                self.err(unknown);
                None
            }
        }
    }

    /// Walk `args` purely for error collection. Used alongside
    /// `lookup_type_or_err` when the caller has already emitted its
    /// own diagnostic and wants the argument expressions type-checked
    /// so their own errors surface in the same compile pass, even
    /// though the containing expression is being discarded.
    pub(crate) fn walk_args_for_errors(&mut self, args: &[axle_ast::expression::Expression]) {
        for a in args {
            let _ = expr::convert_expression(self, a);
        }
    }

    /// Render a [`TypeId`] for user-facing diagnostics, as [`Self::pretty_type`]
    /// renders the type it names.
    pub(crate) fn pretty_type_id(&self, id: TypeId) -> String {
        self.pretty_type(&HirType::User(id))
    }

    /// Pretty-print a [`HirType`] for user-facing diagnostics.
    /// Recurses through pointer / collection wrappers, so a
    /// `HeapOwned(User(TypeId(3)))` shows as `Point`, and a type parameter
    /// shows under the name its declaration gives it.
    ///
    /// Thin wrapper around [`axle_hir::pretty::pretty_type_named`] — the
    /// canonical implementation lives there so late-pass checkers
    /// (`flow`, `return_type`, …) can format diagnostics without
    /// holding a `&LowerCtx`.
    pub(crate) fn pretty_type(&self, ty: &axle_hir_core::ty::HirType) -> String {
        pretty::pretty_type_named(&self.program.types, ty, &self.type_param_scope)
    }

    /// Report that `ty` lacks the trait `bound`, with the declaration that grants
    /// it to a type of its kind.
    pub(crate) fn err_missing_trait(&mut self, ty: &HirType, bound: TypeId, span: Span) {
        let declared = ty
            .peel_class_id()
            .and_then(|id| Some((id, self.program.resolved_def(id)?.trait_header_keyword()?)));
        let (name, grant) = match declared {
            Some((id, keyword)) => (self.pretty_type_id(id), TraitGrant::Header { keyword }),
            None => (self.pretty_type(ty), TraitGrant::ImplBlock),
        };
        let bound = self.pretty_type_id(bound);
        self.err(SemanticError::trait_bound_not_satisfied(
            &name, &bound, grant, span,
        ));
    }

    /// Render a `(from, to)` type pair for a cast / coercion diagnostic —
    /// the paired form of [`pretty_type`], so a rejection site that names
    /// both ends reads `let (from_p, to_p) = ctx.pretty_pair(&a, &b);`
    /// rather than two separate calls.
    pub(crate) fn pretty_pair(&self, from: &HirType, to: &HirType) -> (String, String) {
        (self.pretty_type(from), self.pretty_type(to))
    }

    /// The refusal for a value of type `from` that cannot fill a slot of type
    /// `to`. A `float` into an integer slot, which the surface `as` cast refuses
    /// the same way, is always [`SemanticError::implicit_float_to_int_forbidden`];
    /// any other pair is worded by `generic`, which receives the rendered
    /// `(from, to)`. Every site that fits a value to a declared slot — an
    /// argument, a `let`, an assignment — builds its refusal here, so the one
    /// mistake reads one way wherever it is made.
    pub(crate) fn slot_mismatch(
        &self,
        from: &HirType,
        to: &HirType,
        span: Span,
        generic: impl FnOnce(&str, &str) -> SemanticError,
    ) -> SemanticError {
        let (from_p, to_p) = self.pretty_pair(from, to);
        match from.is_float_into_integer(to) {
            true => SemanticError::implicit_float_to_int_forbidden(&from_p, &to_p, span),
            false => generic(&from_p, &to_p),
        }
    }

    /// Emit the diagnostic for a call argument whose type isn't assignable to
    /// its parameter slot.
    ///
    /// `expected` is the parameter slot (`to`), `found` is the argument that was
    /// passed (`from`) — the natural reading of a call mismatch. (`from` flows
    /// into `to`, so the assignability order is the reverse of the diagnostic's.)
    pub(crate) fn err_argument_mismatch(&mut self, from: &HirType, to: &HirType, span: Span) {
        let refusal = self.slot_mismatch(from, to, span, |from_p, to_p| {
            SemanticError::argument_type_mismatch(to_p, from_p, span)
        });
        self.err(refusal);
    }
}

#[cfg(test)]
mod tests {
    use std::slice;

    use axle_diagnostics::Span;

    use super::*;
    use crate::error::ErrorCode;

    /// `lookup_type_or_err` on an unregistered name emits E0014 and
    /// returns `None` — it must never mint a `TypeId(0)` sentinel
    /// (CONV-025).
    #[test]
    fn test_lookup_type_or_err_unknown_emits_e0014_and_returns_none() {
        let mut ctx = LowerCtx::new();
        let got = ctx.lookup_type_or_err("Inconnu", Span::dummy());
        assert!(got.is_none(), "unknown type must resolve to None");
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0014),
            "an unknown type must surface E0014; got {:#?}",
            ctx.errors
        );
    }

    /// `walk_args_for_errors` type-checks each argument for its side
    /// effects (diagnostic accumulation) even though the produced
    /// `HirExpr`s are discarded — an undefined identifier argument must
    /// land an error in the sink.
    #[test]
    fn test_walk_args_for_errors_accumulates_diagnostics() {
        use axle_ast::expression::{Expression, ExpressionKind};
        use axle_ast::NodeId;

        let mut ctx = LowerCtx::new();
        let bad = Expression::new(
            ExpressionKind::Identifier("ghost".to_string()),
            Span::dummy(),
            NodeId::new(0),
        );
        assert!(ctx.errors.is_empty());
        ctx.walk_args_for_errors(slice::from_ref(&bad));
        assert!(
            !ctx.errors.is_empty(),
            "an undefined-identifier argument must accumulate a diagnostic"
        );
    }
}
