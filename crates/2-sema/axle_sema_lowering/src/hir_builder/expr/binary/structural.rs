//! `==` / `!=` on a type that declares its own `equals`.
//!
//! A struct, an enum with a payload and a class have no machine word to
//! compare: their equality is whatever the type says it is, which is a derived
//! (`@derive(Eq)`) or hand-written `equals(other)`. The comparison is therefore
//! written as that call, with `!=` the call compared against `false`, so
//! nothing downstream learns a new comparison shape. A type without `equals`
//! is left as a comparison, which `aggregate_equality` refuses.
//!
//! Entry: the two operands are lowered. Exit: the call, or the operands handed
//! back untouched.

use axle_diagnostics::Span;
use axle_hir_core::ids::{MethodId, TypeId};
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCallTarget, HirCmpBinary, HirExpr, HirExprKind};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::struct_receiver::value_receiver_as_ptr;

/// The method every equality-bearing type spells its comparison with.
const EQUALS: &str = "equals";

/// An `equals` found on a type: where it is declared and which slot it holds.
struct DeclaredEquals {
    class: TypeId,
    method: MethodId,
}

/// What a comparison became: a call of the declared `equals`, or its two
/// operands handed back for the built-in comparison.
pub(super) enum EqualsRewrite {
    /// `lhs.equals(rhs)`, negated for `!=`.
    Called(HirExpr),
    /// No declared equality applies; the operands are untouched.
    Declined { lhs: HirExpr, rhs: HirExpr },
}

/// Rewrite `lhs <op> rhs` into `lhs.equals(rhs)` when the left type declares
/// one; hand the operands back otherwise.
pub(super) fn through_equals(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> EqualsRewrite {
    let declared = match op {
        CmpOp::Eq | CmpOp::NotEq => declared_equals(ctx, &lhs.ty, &rhs.ty),
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => None,
    };
    let Some(equals) = declared else {
        return EqualsRewrite::Declined { lhs, rhs };
    };
    let receiver = value_receiver_as_ptr(ctx, lhs);
    let call = ctx.make_call(
        span,
        HirType::Bool,
        HirCallTarget::Method {
            class: equals.class,
            method: equals.method,
        },
        vec![receiver, rhs],
        span,
    );
    EqualsRewrite::Called(match op {
        CmpOp::NotEq => negated(ctx, call, span),
        CmpOp::Eq | CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => call,
    })
}

/// The `equals` the left operand's type declares or inherits, when both
/// operands are of a type whose equality is declared.
fn declared_equals(ctx: &LowerCtx, lhs: &HirType, rhs: &HirType) -> Option<DeclaredEquals> {
    if !ctx.program.needs_declared_equality(lhs) || !ctx.program.needs_declared_equality(rhs) {
        return None;
    }
    let owner = ctx.program.equality_owner(lhs)?;
    ctx.program.base_chain(owner).find_map(|class| {
        let entry = ctx.naming.sigs.method_overloads(class, EQUALS)?.first()?;
        let function = ctx.program.functions.get(entry.function.0 as usize)?;
        // The receiver and one operand, and not a static function.
        let takes_one_operand = function.params.len() == 2 && !function.kind.is_static_method();
        takes_one_operand.then_some(DeclaredEquals {
            class,
            method: entry.method,
        })
    })
}

/// `call == false`, the form `!=` takes.
fn negated(ctx: &mut LowerCtx, call: HirExpr, span: Span) -> HirExpr {
    let falsity = ctx.make_expr(span, HirType::Bool, HirExprKind::BoolLiteral(false));
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op: CmpOp::Eq,
            lhs: Box::new(call),
            rhs: Box::new(falsity),
            unified_ty: HirType::Bool,
        }),
    )
}
