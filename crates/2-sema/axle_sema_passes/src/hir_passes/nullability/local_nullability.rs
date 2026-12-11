//! Stamp [`HirLocal::nullability`](axle_hir::program::HirLocal::nullability) and
//! `Capture::nullability`: whether a binding can hold a null its type denies
//! (`let x = cells[i]` over an unwritten `new Shared<T>[n]` slot).
//!
//! Runs before `refcount_balance`; the refcount nodes, `drop_insertion` and
//! `load_abi_attrs` read the stamp.
//!
//! `NonNull` only when every value the local can hold traces to a producer the
//! frame vouches for ([`super::value_needs`]); anything else (no initialiser,
//! compound write, `&x`, a borrowing capture, a non-`let` binder) is
//! `MaybeNull`.
//!
//! A parameter is one of those producers when every call site proves its
//! argument ([`super::param_nullability`]), and its `nullability` is stamped
//! here too.
//!
//! A by-value capture copies the value and cannot write it back, so it leaves
//! the proof alone and the capture inherits it. A function's
//! `return_nullability` is the same question asked of every value it returns.
//!
//! A wrong `MaybeNull` costs a compare, a wrong `NonNull` a store through a
//! null header.
//!
//! Each body is read once ([`BodyReading`]). The interprocedural proof and each
//! frame's own are asked of that reading, so no proof walks a body again.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::PointerNullability;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::body_reading::BodyReading;
use super::param_nullability::ProvenParams;

/// Stamp every parameter and local of every function, each function's returned
/// value, and every closure capture it builds.
pub fn run(program: &mut HirProgram) {
    let bodies: Vec<BodyReading> = program
        .functions
        .iter()
        .map(|f| BodyReading::of(&f.body))
        .collect();
    let proven_params = ProvenParams::of(program, &bodies);
    for (position, (f, body)) in program.functions.iter_mut().zip(&bodies).enumerate() {
        let params = proven_params.of_function(position, f);
        let proof = FrameProof {
            locals: body.non_null_locals(&params),
            params,
        };
        proof.stamp(f, body);
    }
}

/// The bindings one function's frame proves non-null.
struct FrameProof {
    locals: HashSet<LocalId>,
    /// The parameters every call site backs.
    params: HashSet<ParamId>,
}

impl FrameProof {
    /// Write the proof on `f`, whose reading is `body`. The captures are the
    /// only stamp that lives inside the body, so a body that builds no closure
    /// is not walked.
    fn stamp(&self, f: &mut HirFunction, body: &BodyReading) {
        for param in &mut f.params {
            param.set_nullability(PointerNullability::when_proven(
                self.params.contains(&param.id),
            ));
        }
        for local in &mut f.locals {
            local.set_nullability(PointerNullability::when_proven(
                self.locals.contains(&local.id),
            ));
        }
        let returns_proven = body.returned.met_by(&self.locals, &self.params);
        f.set_return_nullability(PointerNullability::when_proven(returns_proven));
        if body.builds_closures {
            CaptureStamp { proof: self }.visit_block(&mut f.body);
        }
    }
}

/// Stamp each closure capture from the creating frame's proof: a captured
/// local inherits its own, a captured parameter keeps its guard as a bare
/// parameter operand does.
struct CaptureStamp<'a> {
    proof: &'a FrameProof,
}

impl HirVisitMut for CaptureStamp<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Closure(closure) = &mut expr.kind {
            for capture in &mut closure.captures {
                let nullability = match capture.source {
                    CaptureSource::Local(id) => {
                        PointerNullability::when_proven(self.proof.locals.contains(&id))
                    }
                    CaptureSource::Param(_) | CaptureSource::SelfRecv => {
                        PointerNullability::MaybeNull
                    }
                };
                capture.set_nullability(nullability);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ops::{ArithOp, CompoundOp};

    use axle_hir::expr::{HirCompoundExpr, HirLValue};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use super::super::test_support::{
        assign, body, declare, expr, fresh, global, null, read, stmt,
    };
    use super::*;

    fn returning(value: HirExpr) -> HirStmt {
        stmt(HirStmtKind::Return(Some(value)))
    }

    /// The stamp `proof` writes on a function whose body is `stmts`.
    fn stamped(proof: &FrameProof, stmts: Vec<HirStmt>) -> HirFunction {
        let mut f = HirFunction {
            body: body(stmts),
            ..Default::default()
        };
        let reading = BodyReading::of(&f.body);
        proof.stamp(&mut f, &reading);
        f
    }

    /// A frame that proves exactly `locals`, and no parameter.
    fn frame(locals: &[u32]) -> FrameProof {
        FrameProof {
            locals: locals.iter().copied().map(LocalId::new).collect(),
            params: HashSet::new(),
        }
    }

    /// A function's returned value is `NonNull` only when every `return`
    /// carries a value the frame proves.
    #[test]
    fn test_frame_proof_stamps_the_return_from_every_returned_value() {
        let proven = stamped(&frame(&[0]), vec![returning(fresh()), returning(read(0))]);
        let unproven_local = stamped(&frame(&[]), vec![returning(read(0))]);
        let unvouched = stamped(&frame(&[0]), vec![returning(read(0)), returning(global())]);
        assert_eq!(proven.return_nullability, PointerNullability::NonNull);
        assert_eq!(
            unproven_local.return_nullability,
            PointerNullability::MaybeNull
        );
        assert_eq!(unvouched.return_nullability, PointerNullability::MaybeNull);
    }

    /// A body that returns no value leaves no value to be null.
    #[test]
    fn test_frame_proof_stamps_a_body_returning_nothing_non_null() {
        let silent = stamped(&frame(&[]), vec![]);
        assert_eq!(silent.return_nullability, PointerNullability::NonNull);
    }

    fn proven_locals(stmts: Vec<HirStmt>) -> HashSet<LocalId> {
        BodyReading::of(&body(stmts)).non_null_locals(&HashSet::new())
    }

    /// A `let` initialised from a fresh allocation is proven non-null.
    #[test]
    fn test_non_null_locals_fresh_allocation_is_proven() {
        let proven = proven_locals(vec![declare(0, fresh())]);
        assert!(proven.contains(&LocalId::new(0)));
    }

    /// A `null` initialiser is never proven, while a sibling fresh allocation in
    /// the same body still is, so the refusal is per local.
    #[test]
    fn test_non_null_locals_null_initialiser_is_not_proven() {
        let proven = proven_locals(vec![declare(0, null()), declare(1, fresh())]);
        assert!(!proven.contains(&LocalId::new(0)));
        assert!(proven.contains(&LocalId::new(1)));
    }

    /// A global read is a value this body cannot see the contents of, so the
    /// local it initialises is refused while the fresh sibling stays proven.
    #[test]
    fn test_non_null_locals_global_read_is_not_proven() {
        let proven = proven_locals(vec![declare(0, global()), declare(1, fresh())]);
        assert!(!proven.contains(&LocalId::new(0)));
        assert!(proven.contains(&LocalId::new(1)));
    }

    /// `x += 1` writes the binding in place and so makes it opaque: the local is
    /// refused even though its initialiser is a fresh allocation. The untouched
    /// twin proves the initialiser alone is enough.
    #[test]
    fn test_non_null_locals_compound_write_is_not_proven() {
        let bump = stmt(HirStmtKind::Expression(expr(HirExprKind::Compound(
            HirCompoundExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(0)),
                op: CompoundOp::Arith(ArithOp::Add),
                value: Box::new(expr(HirExprKind::IntLiteral(1))),
            },
        ))));
        assert!(proven_locals(vec![declare(0, fresh())]).contains(&LocalId::new(0)));
        assert!(!proven_locals(vec![declare(0, fresh()), bump]).contains(&LocalId::new(0)));
    }

    /// `&x` hands out the binding, so anything may rebind it without a visible
    /// store: the local is opaque and refused. The untouched twin stays proven.
    #[test]
    fn test_non_null_locals_address_taken_is_not_proven() {
        let take = stmt(HirStmtKind::Expression(expr(HirExprKind::AddrOf(
            Box::new(read(0)),
        ))));
        assert!(proven_locals(vec![declare(0, fresh())]).contains(&LocalId::new(0)));
        assert!(!proven_locals(vec![declare(0, fresh()), take]).contains(&LocalId::new(0)));
    }

    /// A later `x = null` joins the local's definitions and breaks the proof; a
    /// later `x = fresh` keeps it, so the fixpoint reads every assigned value.
    #[test]
    fn test_non_null_locals_reassigned_to_null_is_not_proven() {
        let nulled = proven_locals(vec![declare(0, fresh()), assign(0, null())]);
        assert!(!nulled.contains(&LocalId::new(0)));
        let refreshed = proven_locals(vec![declare(0, fresh()), assign(0, fresh())]);
        assert!(refreshed.contains(&LocalId::new(0)));
    }

    /// A rebind chain through a cycle of locals, all seeded by a fresh allocation,
    /// is proven as a whole: the greatest fixpoint keeps a cycle whose every
    /// entry point is trusted.
    #[test]
    fn test_non_null_locals_rebind_cycle_seeded_by_fresh_is_proven() {
        let proven = proven_locals(vec![
            declare(0, fresh()),
            declare(1, read(0)),
            assign(0, read(1)),
        ]);
        assert!(proven.contains(&LocalId::new(0)));
        assert!(proven.contains(&LocalId::new(1)));
    }
}
