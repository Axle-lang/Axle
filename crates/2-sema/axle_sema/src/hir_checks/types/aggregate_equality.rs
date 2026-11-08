//! `==` / `!=` on an operand no comparison lowering can consume (E0761).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR. Equality lowers to a comparison of two
//! *words*: a numeric compare, a pointer identity on a class / exception / trait
//! object, `__stringEquals` on a `string`, an enum's tag. An **aggregate** (a
//! `struct`, a tuple, a fixed-size `T[N]`, a SIMD vector, a function value) is none of those, and
//! what "equal" means for a field the author never put in the identity is a
//! decision, not a derivation.
//!
//! `binary::cmp` accepts the pair (the types are compatible) but cannot ask
//! whether a *lowering* exists: a `User(id)` declared later in the file is still
//! a placeholder while an earlier body lowers, and asking there would refuse
//! `b == Button::Right` for an `enum` declared below its use. So it is asked
//! here, once the type table is complete, as for `extern_layout` and
//! `type_circuit`.
//!
//! Entry: the type table is final and every `CmpBinary` carries resolved operand
//! types. Exit: unchanged program; one E0761 per refused comparison. An
//! aggregate reaching codegen's scalar core is then an internal breach.
//!
//! Still accepted: `x == null` over a `T | null` aggregate, a present-flag test
//! `cmp::nullable` answers without the payload, and a function value tested
//! against the `null` literal, which types as the function itself. Ordering needs no arm:
//! `binary::cmp` refuses every non-numeric operand at lowering.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{ArraySize, CmpOp, HirExpr, HirExprKind, HirProgram, HirType};

use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty;

/// Walk every user function and refuse each aggregate equality.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        let mut visitor = AggregateEquality { program, errors };
        walk_hir_block(&mut visitor, &f.body);
    });
}

struct AggregateEquality<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for AggregateEquality<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::CmpBinary(cb) = &expr.kind {
            let tests_null = matches!(cb.lhs.kind, HirExprKind::NullLiteral)
                || matches!(cb.rhs.kind, HirExprKind::NullLiteral);
            if matches!(cb.op, CmpOp::Eq | CmpOp::NotEq) && !tests_null {
                self.check_operands(&cb.lhs.ty, &cb.rhs.ty, expr.span);
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl AggregateEquality<'_> {
    /// Refuse the pair when either side is an aggregate and neither is the
    /// bare `null` literal.
    fn check_operands(&mut self, lhs: &HirType, rhs: &HirType, span: axle_diagnostics::Span) {
        if is_bare_null(lhs) || is_bare_null(rhs) {
            return;
        }
        // The left operand names the type; both are aggregates in practice.
        let offender = [lhs, rhs]
            .into_iter()
            .find(|ty| self.is_aggregate(ty))
            .cloned();
        if let Some(ty) = offender {
            let pretty = pretty::pretty_type(&self.program.types, &ty);
            self.errors
                .push(SemanticError::equality_on_aggregate(&pretty, span));
        }
    }

    /// `true` when a value of `ty` is an aggregate the comparison core cannot
    /// take.
    ///
    /// Exhaustive over [`HirType`]: a new variant must be answered here before it
    /// can be compared. The `false` arms are grouped by *why* (a word, an address,
    /// a shape lowering already refuses).
    fn is_aggregate(&self, ty: &HirType) -> bool {
        match ty {
            // Only a `struct` is an aggregate `User`; the rest are addresses or a tag.
            HirType::User(id) => self.program.is_struct_type(*id),
            // Inline storage versus a pointer to a buffer.
            HirType::Array {
                size: ArraySize::Static(_),
                ..
            } => true,
            // A function value is a code address paired with its captured
            // environment: two lambdas of one body differ by environment, and
            // no comparison lowering reads the pair.
            HirType::Tuple(_) | HirType::Vec { .. } | HirType::Function(_) => true,
            // Comparable exactly when its payload is (`cmp::nullable` folds in the
            // present flag); the bare `null` literal never reaches here.
            HirType::Nullable(inner) => self.is_aggregate(inner),

            // Words: compared numerically.
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            // Addresses: compared by identity, or by content for a `string`.
            | HirType::String
            | HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::ArenaRef(..)
            // An applied trait object is an address like the bare one.
            | HirType::TraitObject { .. }
            // Already refused or never compared: `Unit` is an errored operand,
            // `Range` / `Future` are not `==`-able, `TypeParam` is gone, `Error` reported.
            | HirType::Unit
            | HirType::Range(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}

/// The bare `null` literal, `Nullable<Unit>`; against a nullable aggregate it is
/// a present-flag test and lowers.
fn is_bare_null(ty: &HirType) -> bool {
    matches!(ty, HirType::Nullable(inner) if matches!(**inner, HirType::Unit))
}
