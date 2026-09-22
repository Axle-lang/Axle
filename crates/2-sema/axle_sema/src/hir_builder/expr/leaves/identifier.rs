//! `Identifier(name)` — resolve a bare name through [`ScopeEnv`].
//!
//! A hit becomes either `HirExprKind::Local` or `HirExprKind::Param`,
//! typed from the `Symbol`. A miss pushes an
//! [`ErrorCode::E0002`](crate::error::ErrorCode) diagnostic and
//! produces an `Error` placeholder so the rest of the tree still
//! walks.
//!
//! Bare identifiers resolve only against the local/parameter scope.
//! Free-function names go through the dedicated call dispatcher;
//! type and constant lookups have their own resolution paths. Any
//! name reaching this lookup that is neither a local nor a parameter
//! is, by construction, an undefined variable.

use axle_diagnostics::Span;
use axle_hir::naming::INTERNAL_PREFIX;
use axle_hir::{
    CastKind, FnAbi, FunctionSig, HirCastExpr, HirExpr, HirExprKind, HirFieldExpr, HirType,
    HirTypeDef, ScalarSignedness,
};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::access::self_field_ref;
use crate::hir_builder::null_scope::NullKey;
use crate::hir_builder::scope::SymbolKind;
use crate::hir_builder::type_scope::TypeKey;

pub(crate) fn check(ctx: &mut LowerCtx, name: &str, span: Span) -> HirExpr {
    // `__`-prefixed identifiers are reserved for the compiler and
    // stdlib; user code must not reference them. The stdlib itself
    // does (e.g. `__string_concat`), so the rule is gated on
    // `is_stdlib_module`.
    if !ctx.opts.is_stdlib_module && name.starts_with(INTERNAL_PREFIX) {
        ctx.err(SemanticError::reserved_internal_identifier(name, span));
        return ctx.make_error(span, HirType::Unit);
    }

    let resolved = ctx.fn_ctx.scope.lookup(name).cloned();
    match resolved {
        Some(sym) => {
            let kind = match sym.kind {
                SymbolKind::Local(id) => HirExprKind::Local(id),
                SymbolKind::Param(id) => HirExprKind::Param(id),
            };
            // Nullable smart-cast: a binding the flow proved non-null
            // (`if (v != null) { … v … }`) reads as its peeled payload
            // type, so `v` is usable as `T` directly — in arithmetic,
            // casts, and call arguments, not just field access.
            if let Some(unwrapped) = nullable_smart_cast(ctx, &kind, &sym.ty, span) {
                return unwrapped;
            }
            // Smart-cast: a read of a binding the flow proved to be a
            // subclass (`if (b is Dirt) { b … }`) carries the narrowed
            // type, so member resolution and a proven `b as Dirt` see
            // `Dirt`. Reads only — the lvalue path keeps the declared
            // type, and a reassignment clears the proof.
            let ty = narrowed_read_type(ctx, &kind, sym.ty);
            ctx.make_expr(span, ty, kind)
        }
        None => {
            // Inside a class method, bare names that aren't locals /
            // params resolve to implicit `self.field`. Class-method
            // convert pins `ctx.fn_ctx.current_class` to the enclosing
            // TypeId; we look up `name` in that class's field layout
            // and, on hit, rewrite the expression to a `Field
            // { receiver: self, index, origin }` read.
            if let Some(hir) = try_resolve_as_self_field(ctx, name, span) {
                return hir;
            }
            // Top-level `let` / `const` globals — emit the dedicated
            // `HirExprKind::Global` variant so codegen looks them up
            // through `HirProgram.globals`.
            if let Some((gid, ty)) = ctx.naming.ids.lookup_global(name) {
                let ty = ty.clone();
                return ctx.make_expr(span, ty, HirExprKind::Global(gid));
            }
            // A bare top-level function name in value position becomes a
            // first-class function value (`apply(dbl, …)`, `let f = dbl;`) —
            // the same `FnValue` a non-capturing lambda yields, typed by the
            // callee's signature so it flows into a `(params) => ret` slot and
            // is called indirectly.
            if let Some(hir) = try_resolve_as_fn_value(ctx, name, span) {
                return hir;
            }
            ctx.err(SemanticError::undefined_variable(name, span));
            ctx.make_error(span, HirType::Unit)
        }
    }
}

/// Apply any `is`-narrowing proof in scope to a binding read. Returns
/// the narrowed type only when the proven class is a **strict subclass**
/// of the declared one — never widening to a superclass nor crossing to
/// an unrelated class — so a redundant `if (dog is Animal)` can't
/// downgrade `dog`'s view to `Animal`.
/// Nullable smart-cast: when `declared` is `T | null` and the flow has
/// proved the binding non-null in the current scope (`if (v != null)`,
/// or the else of `if (v == null) return`), read it as `T` — the base
/// read at the nullable type peeled by a [`CastKind::NullableUnwrap`]
/// that codegen extracts. Returns `None` when the binding isn't nullable
/// or isn't proven non-null here, leaving the plain / subclass read path.
///
/// Reads only: the lvalue path keeps the declared `T | null`, and a
/// reassignment clears the proof — same discipline as the subclass
/// smart-cast in [`narrowed_read_type`].
fn nullable_smart_cast(
    ctx: &mut LowerCtx,
    kind: &HirExprKind,
    declared: &HirType,
    span: Span,
) -> Option<HirExpr> {
    let HirType::Nullable(inner) = declared else {
        return None;
    };
    let nkey = match kind {
        HirExprKind::Local(id) => NullKey::Local(*id),
        HirExprKind::Param(id) => NullKey::Param(*id),
        _ => return None,
    };
    if !ctx.fn_ctx.null_scope.is_non_null(nkey) {
        return None;
    }
    // Compose with the strict-subclass narrowing: a `T | null` binding
    // also proved a subclass (`if (v is Dirt)`) must read as the narrowed
    // `Dirt`, not the declared inner `T`. Peeling the nullable alone would
    // drop the `is`-proof, so member resolution and a proven `v as Dirt`
    // would mis-dispatch statically / reject a valid downcast. Threading
    // the peeled inner through `narrowed_read_type` keeps both proofs.
    let peeled = narrowed_read_type(ctx, kind, (**inner).clone());
    let base = ctx.make_expr(span, declared.clone(), kind.clone());
    Some(ctx.make_expr(
        span,
        peeled.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(base),
            to: peeled,
            kind: CastKind::NullableUnwrap,
            narrowing_fit: Default::default(),
        }),
    ))
}

fn narrowed_read_type(ctx: &LowerCtx, kind: &HirExprKind, declared: HirType) -> HirType {
    let key = match kind {
        HirExprKind::Local(id) => TypeKey::Local(*id),
        HirExprKind::Param(id) => TypeKey::Param(*id),
        _ => return declared,
    };
    let Some(narrowed) = ctx.fn_ctx.type_scope.narrowed(key) else {
        return declared;
    };
    let (Some(n), Some(d)) = (narrowed.peel_class_id(), declared.peel_class_id()) else {
        return declared;
    };
    if n == d {
        return declared;
    }
    // Class refinement: the proof narrows a base binding to a strict
    // subclass (`if (b is Dirt) { b … }` reads `b` as `Dirt`). Never
    // widening to a superclass — a redundant `if (dog is Animal)` can't
    // downgrade `dog`'s view to `Animal`.
    if ctx.is_subclass_or_same(n, d) {
        return narrowed;
    }
    // Trait capability refinement: `if (m is Flies) { m … }` where
    // `m : dyn Mob` reads `m` as `dyn Flies`, so `m.flee()` resolves
    // against the Flies contract and `m as Flies` collapses to an
    // identity reinterpret. Sound at the point the `is` proved true (the
    // runtime object implements Flies). Skipped when the declared type
    // already statically satisfies the proven trait (`d` is-a `n`) — that
    // would widen away the more specific declared view, mirroring the
    // class-side downward-only guard.
    if is_trait_type(ctx, n) && !ctx.is_subclass_or_same(d, n) {
        return narrowed;
    }
    declared
}

/// `true` when `id` names a `trait` type def. Bounds-safe — an
/// out-of-range id degrades to `false`.
fn is_trait_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Trait { .. })
    )
}

/// Resolve a bare top-level function name in value position to a first-class
/// function value (`HirExprKind::FnValue`) typed by the callee's signature.
///
/// Restricted to a non-generic, non-async free function: a generic template
/// has no single concrete signature to expose, and an async function yields a
/// `Future` rather than a plain callable — both fall through to the
/// undefined-variable diagnostic rather than minting an ill-typed value.
fn try_resolve_as_fn_value(ctx: &mut LowerCtx, name: &str, span: Span) -> Option<HirExpr> {
    let fid = ctx.naming.ids.lookup_function(name)?;
    let func = ctx.program.functions.get(fid.0 as usize)?;
    if !func.type_params.is_empty() || func.is_async {
        return None;
    }
    let sig = FunctionSig {
        params: func.params.iter().map(|p| p.ty.clone()).collect(),
        return_type: Box::new(func.return_type.clone()),
        is_async: false,
        is_variadic: false,
        abi: FnAbi::Axle,
    };
    Some(ctx.make_expr(span, HirType::Function(sig), HirExprKind::FnValue(fid)))
}

fn try_resolve_as_self_field(ctx: &mut LowerCtx, name: &str, span: Span) -> Option<HirExpr> {
    let r = self_field_ref(ctx, name, span)?;
    Some(ctx.make_expr(
        span,
        r.field_ty,
        HirExprKind::Field(HirFieldExpr::new(Box::new(r.receiver), r.index, r.class_id)),
    ))
}

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_hir::{LocalId, ParamId};

    use super::*;
    use crate::hir_builder::scope::Symbol;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn resolves_local_to_local_variant() {
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "x".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(3)),
                ty: HirType::I32,
                mutability: Mutability::Mutable,
            },
        );
        let e = check(&mut ctx, "x", sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Local(id) = e.kind else {
            panic!("expected Local");
        };
        assert_eq!(id.0, 3);
    }

    #[test]
    fn resolves_param_to_param_variant() {
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Param(ParamId::new(7)),
                ty: HirType::Bool,
                mutability: Mutability::Mutable,
            },
        );
        let e = check(&mut ctx, "p", sp());
        assert_eq!(e.ty, HirType::Bool);
        let HirExprKind::Param(id) = e.kind else {
            panic!("expected Param");
        };
        assert_eq!(id.0, 7);
    }

    #[test]
    fn unresolved_name_emits_error_and_placeholder() {
        let mut ctx = LowerCtx::new();
        let e = check(&mut ctx, "ghost", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(e.ty, HirType::Unit);
        let errs = ctx.take_errors();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("ghost"));
    }

    #[test]
    fn double_underscore_identifier_rejected_in_user_code() {
        let mut ctx = LowerCtx::new();
        // Default ctx has is_stdlib_module = false.
        let e = check(&mut ctx, "__string_concat", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        let errs = ctx.take_errors();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("reserved"));
    }

    #[test]
    fn double_underscore_identifier_allowed_in_stdlib_module() {
        let mut ctx = LowerCtx::new();
        ctx.opts.is_stdlib_module = true;
        // Should NOT emit a reserved-identifier error. An
        // undefined-variable diagnostic is still expected because
        // the scope is empty, but the error text differs.
        let _ = check(&mut ctx, "__string_concat", sp());
        let errs = ctx.take_errors();
        assert_eq!(errs.len(), 1);
        assert!(!errs[0].message.contains("reserved"));
    }
}
