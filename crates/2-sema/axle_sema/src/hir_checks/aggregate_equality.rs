//! `==` / `!=` on an operand no comparison lowering can consume (E0761).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR. Equality lowers to a comparison of
//! two *words*: a numeric compare on a scalar, a pointer identity on a class /
//! exception / trait object, `__stringEquals` on a `string`, an enum's tag on
//! an `enum`. An **aggregate** — a `struct`, a tuple, a fixed-size `T[N]`, a
//! SIMD vector — is none of those, and there is no structural comparison to
//! fall back on: what "equal" means for a field the author never said was part
//! of the identity is a decision, not a derivation.
//!
//! Sema's `binary::cmp` accepts the pair, and correctly: the two types *are*
//! compatible, which is the question it asks. What it cannot ask is whether a
//! *lowering* exists, because that reads the operand's type definition, and a
//! `User(id)` declared later in the file is still a placeholder while a body
//! above it is being lowered (a `struct` placeholder stands in for every kind).
//! Asking there would refuse `b == Button::Right` for an `enum` declared below
//! its use. So the question is asked here, once the type table is complete —
//! the same reason `extern_layout` and `type_circuit` are late checks.
//!
//! # Entry / exit invariants
//!
//! Entry: the type table is final and every `CmpBinary` carries its operands'
//! resolved types. Exit: the program is unchanged; one E0761 per refused
//! comparison. Codegen's `ops::cmp` may then treat an aggregate reaching its
//! scalar core as the internal invariant breach it is.
//!
//! # What is deliberately still accepted
//!
//! `x == null` where `x` is a `T | null` over an aggregate. That is a
//! present-flag test — `cmp::nullable` answers it without ever looking at the
//! payload — so it lowers, and it is the one shape a nullable aggregate is
//! written for. Ordering (`<`, `>=`, …) needs no arm here: `binary::cmp`
//! already refuses every non-numeric operand at lowering, where the answer
//! does not depend on another type's definition.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{ArraySize, CmpOp, HirExpr, HirExprKind, HirProgram, HirType};

use super::harness;
use crate::error::SemanticError;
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
            if matches!(cb.op, CmpOp::Eq | CmpOp::NotEq) {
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
        // The left operand names the type in the message when both are
        // aggregates, which they are in every realistic case: the pair only
        // typechecks because the two are compatible.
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
    /// Exhaustive over [`HirType`], with no wildcard: the question is "does a
    /// comparison lowering exist for this shape", and a variant added to the
    /// type system has to be answered here before it can be compared. The
    /// arms that answer `false` are grouped by *why* — a word, an address, or
    /// a shape lowering already refuses — so the grouping is the reasoning
    /// rather than a list.
    fn is_aggregate(&self, ty: &HirType) -> bool {
        match ty {
            // A `struct` is the one `User` kind whose value is an aggregate;
            // a class, an exception and a trait object are addresses, and an
            // `enum` is its tag.
            HirType::User(id) => self.program.is_struct_type(*id),
            // A fixed-size array sits inline in its storage; a dynamic one is
            // the pointer to its buffer.
            HirType::Array {
                size: ArraySize::Static(_),
                ..
            } => true,
            HirType::Tuple(_) | HirType::Vec { .. } => true,
            // A nullable is its payload once present, and the present flag is
            // what `cmp::nullable` folds in — so it is comparable exactly when
            // its payload is. (`Nullable<Unit>`, the bare `null` literal, is
            // handled by the caller and never reaches here as an operand
            // pair.)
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
            | HirType::Function(_)
            // Shapes lowering already refuses to compare, or that never reach
            // a comparison at all: `Unit` is an already-errored operand, a
            // `Range` / `Task` / `Future` is not `==`-able, a `TypeParam` is
            // gone by the time this runs, and `Error` is a reported node.
            | HirType::Unit
            | HirType::Range(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}

/// `true` for the bare `null` literal — `Nullable<Unit>`, which carries no
/// payload. Comparing one against a nullable aggregate is a present-flag test
/// and lowers; it is the shape a nullable aggregate exists to be asked.
fn is_bare_null(ty: &HirType) -> bool {
    matches!(ty, HirType::Nullable(inner) if matches!(**inner, HirType::Unit))
}
