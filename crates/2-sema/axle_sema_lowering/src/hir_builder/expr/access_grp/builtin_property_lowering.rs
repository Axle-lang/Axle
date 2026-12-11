//! Built-in property reads — `arr.length`, `string.length`,
//! `string.byteLength`.
//!
//! A built-in property is neither a user field nor a method, and the three
//! that exist lower through three different mechanisms. The decision of
//! *which* is not taken here: `axle_hir_core::tables::builtin_properties` is the table that
//! resolves a name against a receiver type and answers with a
//! [`PropertyLowering`], and this module only transcribes that answer into
//! HIR. Adding a property is a row there, not a branch here.
//!
//! Entry: [`lower_builtin_property`], called by the member-access lowering
//! once [`builtin_property`](axle_hir_core::tables::builtin_properties::builtin_property)
//! has resolved the name. Exit: a typed `HirExpr` — an error node of the
//! property's own return type when a call form's callee is not in scope
//! (the bootstrap harness), never a node of the wrong type.

use axle_diagnostics::Span;
use axle_hir_core::tables::builtin_properties::PropertyLowering;
use axle_hir_core::tables::builtins::id_for as builtin_id;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};

use crate::hir_builder::bounds::len_source_of;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::lower_property_call;
use crate::hir_builder::expr::primitive_members;

/// `<receiver>.length` — the element count of an indexable, as `i64`.
///
/// The length source is read through the same classifier the indexed
/// access uses, so `arr.length` and the guard on `arr[i]` can never mean
/// different lengths. Shared with the array `for-of` desugar
/// (`stmt::loops::for_of_array`), which builds the same read for its loop bound: one
/// producer, so the bound the loop counts to is the bound the guard is
/// proven against.
pub(crate) fn array_len_of(ctx: &mut LowerCtx, receiver: HirExpr, span: Span) -> HirExpr {
    let len_source = len_source_of(&receiver.ty);
    ctx.make_expr(
        span,
        HirType::I64,
        HirExprKind::ArrayLen(axle_hir::expr::HirArrayLen {
            receiver: Box::new(receiver),
            len_source,
        }),
    )
}

/// Lower a resolved built-in property to its HIR form: the `ArrayLen`
/// intrinsic (`i64`) for an indexable's element count, a stdlib call on the
/// receiver for a `StdlibCall` property (`string.length` → the codepoint-count
/// helper), or a builtin call for a `Builtin` one (`string.byteLength` → the
/// header read). Either call form whose callee isn't in scope (bootstrap
/// harness) yields an error node of the property's return type.
pub(super) fn lower_builtin_property(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    lowering: PropertyLowering,
    span: Span,
) -> HirExpr {
    match lowering {
        PropertyLowering::ArrayLen => array_len_of(ctx, receiver, span),
        PropertyLowering::StdlibCall { symbol, ret } => {
            lower_property_call(ctx, receiver, symbol, ret.clone(), span)
                .unwrap_or_else(|| ctx.make_error(span, ret))
        }
        PropertyLowering::Builtin { name, ret } => {
            lower_property_builtin(ctx, receiver, name, ret.clone(), span)
                .unwrap_or_else(|| ctx.make_error(span, ret))
        }
        PropertyLowering::CodePoint => primitive_members::char_code(ctx, receiver, span),
    }
}

/// `receiver.<property>` answered by a compiler builtin.
///
/// Nothing to synthesise, look up or widen against: a builtin has no
/// `HirFunction`, its arity and return come from `axle_hir_core::tables::builtins`' spec,
/// and codegen intercepts the target by id. The receiver is argument 0, as on
/// the stdlib-function path — the two differ in who answers, not in the shape.
fn lower_property_builtin(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    builtin_name: &str,
    ret: HirType,
    span: Span,
) -> Option<HirExpr> {
    let id = builtin_id(builtin_name)?;
    Some(ctx.make_call(span, ret, HirCallTarget::Builtin(id), vec![receiver], span))
}
