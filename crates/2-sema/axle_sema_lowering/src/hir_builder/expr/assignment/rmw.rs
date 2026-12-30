//! Read-modify-write recognition — `a[e] = a[e] OP v` ⇒ `Compound`.
//!
//! Pipeline role: the closing step of AST → HIR lowering for a plain `=`
//! ([`crate::hir_builder::expr::assignment::assign`]). It runs **after** the
//! target and the value are lowered, typed and gated, so it can neither add
//! nor drop a diagnostic — it only rebuilds an already-accepted
//! `Assign(place, place OP v)` into the equivalent
//! [`axle_hir::expr::HirCompoundExpr`], the single-evaluation read-modify-write
//! variant `op=` already produces. Codegen then resolves the place once
//! (one index expression, one bounds guard, one address) instead of twice.
//!
//! Entry invariants: `lv` is not [`HirLValue::Error`], `lv_ty` is
//! [`crate::hir_builder::expr::assignment::lvalue_type`] of `lv`, and `rhs`
//! has already passed the assignability gate against `lv_ty`.
//!
//! Exit invariant: [`fold`] answers `Some` only when the rebuilt node is
//! **observationally identical** to the `Assign` it replaces. Four
//! conditions carry that claim, each enforced below:
//!
//! 1. **The dropped evaluation is unobservable.** [`same_place`] accepts a
//!    place, and [`same_expr`] the sub-expressions inside it, only through a
//!    grammar of bindings, literals, field / index reads and eager operators
//!    — no call, no store, no allocation, no short-circuit. Nothing runs
//!    between the two evaluations in the shape being folded (codegen's
//!    `assign` materialises the target address, which stores nothing, and
//!    then lowers the value whose leftmost leaf is the re-read), so a place
//!    inside that grammar yields the same value and the same trap on both
//!    evaluations. Dropping the second is invisible.
//!
//!    A side-effecting index
//!    (`a[f()] = a[f()] + 1`) falls outside the grammar and keeps both
//!    evaluations — under a plain `=` calling `f` twice is the semantics.
//! 2. **The bounds guard still fires on the same inputs.** The surviving
//!    guard is the *target*'s, which codegen emits before the value, so it
//!    already dominated the write; the guard that disappears is the read's,
//!    which tested the same index against the same receiver.
//! 3. **No ownership traffic changes.** `lv_ty` must be numeric, so the
//!    element's load / store carries no retain / release to gain or lose.
//! 4. **The same LLVM instruction comes out.** [`folded_op`] admits only
//!    the operators whose compound lowering is bit-identical to the
//!    stand-alone one, at a width the two forms agree on.

use core::mem;

use axle_hir_core::ops::{ArithOp, CompoundOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArithOverflow;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

/// Rebuild `rhs` as the value half of a read-modify-write when the plain
/// assignment `lv = rhs` is really `place = place OP value`.
///
/// On `Some(op)`, `rhs` is **replaced in place** by the binary's right
/// operand — the only part of the original value still to be evaluated —
/// and the caller emits `Compound { op, target: lv, value: rhs }`. On
/// `None`, `rhs` is untouched and the caller emits the plain `Assign`.
pub(crate) fn fold(lv: &HirLValue, lv_ty: &HirType, rhs: &mut HirExpr) -> Option<CompoundOp> {
    let op = folded_op(lv, lv_ty, rhs)?;
    // `folded_op` answered `Some`, so `rhs` is one of the two binary
    // families below. The `Error` husk is a transient placeholder: the
    // non-binary arm puts the original kind straight back, so no `Error`
    // node can survive this function.
    let operand = match mem::replace(&mut rhs.kind, HirExprKind::Error) {
        HirExprKind::ArithBinary(b) => b.rhs,
        HirExprKind::BitBinary(b) => b.rhs,
        restored => {
            rhs.kind = restored;
            return None;
        }
    };
    *rhs = *operand;
    Some(op)
}

/// The compound operator `lv = rhs` collapses to, or `None` when the
/// assignment is not the read-modify-write idiom or folding it would be
/// observable. See the module `//!` for the four conditions.
fn folded_op(lv: &HirLValue, lv_ty: &HirType, rhs: &HirExpr) -> Option<CompoundOp> {
    // Only an indexed place is worth rebuilding: its address is a program (the
    // index expression, the bounds guard, the GEP) the source spells twice. A
    // `Local` / `Param` place *is* its slot and a `Field` place a constant offset,
    // so a plain `Assign` costs no IR and keeps the `Assign`-reading passes intact.
    let HirLValue::Index { receiver, idx, .. } = lv else {
        return None;
    };
    // An owned / ref-counted / string element would move its read inside
    // the read-modify-write and change the retain / release balance around
    // it. A numeric element's load and store carry no ownership traffic at
    // all, so the question cannot arise.
    if !lv_ty.is_numeric() {
        return None;
    }
    match &rhs.kind {
        HirExprKind::ArithBinary(b) => {
            // `Div` / `Mod` are excluded on purpose: the compound path hardcodes
            // `ScalarSignedness::Signed` and `DivGuardClauses::Full`, so folding an unsigned
            // division would flip `udiv` to `sdiv`, and folding a guard-free one would
            // resurrect the guard. `Add` / `Sub` / `Mul` read neither witness.
            if !matches!(b.op, ArithOp::Add | ArithOp::Sub | ArithOp::Mul) {
                return None;
            }
            // A compound `op=` is the exact operation; a wrapping, saturating or
            // reporting binary has no compound spelling to fold into.
            if b.exactness.meaning != ArithOverflow::Exact {
                return None;
            }
            // The stand-alone binary coerces both operands to `unified_ty`;
            // the compound form coerces them to the slot type. They must be
            // the same width, or the fold would change the arithmetic.
            if b.unified_ty != *lv_ty || b.lhs.ty != *lv_ty || rhs.ty != *lv_ty {
                return None;
            }
            same_place(receiver, idx, &b.lhs).then_some(CompoundOp::Arith(b.op))
        }
        HirExprKind::BitBinary(b) => {
            // A bitwise binary carries no unified type, so every operand is
            // pinned to the slot type directly — then both forms coerce
            // nothing and emit the same instruction. `Shr` and `Ushr` are
            // distinct HIR ops, so no signedness witness is consulted.
            if b.lhs.ty != *lv_ty || b.rhs.ty != *lv_ty || rhs.ty != *lv_ty {
                return None;
            }
            same_place(receiver, idx, &b.lhs).then_some(CompoundOp::Bit(b.op))
        }
        // Every other value shape — a call, a literal, a comparison, a
        // short-circuit, a concatenation — is not `place OP value` and has
        // nothing to fold.
        _ => None,
    }
}

/// `true` when `expr` reads exactly the indexed place `receiver[idx]`
/// writes, through the re-evaluation-free grammar of [`same_expr`].
fn same_place(receiver: &HirExpr, idx: &HirExpr, expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Index(i) => same_expr(receiver, &i.receiver) && same_expr(idx, &i.idx),
        // Not an index read, so not a read of this place.
        _ => false,
    }
}

/// Structural equality restricted to the grammar whose re-evaluation is
/// unobservable: bindings, literals, field / index / length reads, casts,
/// and the eager operators over them.
///
/// The restriction is the safety argument, not a convenience: any node
/// outside the grammar — a call, an assignment, an allocation, a
/// short-circuit, a block — answers `false`, so [`fold`] never removes an
/// evaluation a program could observe. Inside the grammar a node may still
/// *trap* (an index guard, a division), but it traps on the first
/// evaluation exactly as it would on the second, and nothing between them
/// can change the outcome.
///
/// The index stamps (`check`, `idx_signedness`, `len_source`) and the
/// operand signedness witnesses are deliberately not compared: they are
/// per-site policy, not value semantics, and the surviving node keeps the
/// write site's own stamps.
fn same_expr(a: &HirExpr, b: &HirExpr) -> bool {
    // Same shape at a different width is a different computation (an `i8` add
    // wraps where an `i32` one does not); a type mismatch declines the fold.
    if a.ty != b.ty {
        return false;
    }
    match (&a.kind, &b.kind) {
        (HirExprKind::Local(x), HirExprKind::Local(y)) => x == y,
        (HirExprKind::Param(x), HirExprKind::Param(y)) => x == y,
        (HirExprKind::Global(x), HirExprKind::Global(y)) => x == y,
        (HirExprKind::SelfExpr, HirExprKind::SelfExpr) => true,
        (HirExprKind::IntLiteral(x), HirExprKind::IntLiteral(y)) => x == y,
        (HirExprKind::BoolLiteral(x), HirExprKind::BoolLiteral(y)) => x == y,
        (HirExprKind::CharLiteral(x), HirExprKind::CharLiteral(y)) => x == y,
        // Bit equality, not `==`: it is the identity the fold needs, and it
        // is total (no `NaN != NaN` hole).
        (HirExprKind::FloatLiteral(x), HirExprKind::FloatLiteral(y)) => x.to_bits() == y.to_bits(),
        (HirExprKind::Field(x), HirExprKind::Field(y)) => {
            x.index == y.index && x.origin == y.origin && same_expr(&x.receiver, &y.receiver)
        }
        (HirExprKind::Index(x), HirExprKind::Index(y)) => {
            same_expr(&x.receiver, &y.receiver) && same_expr(&x.idx, &y.idx)
        }
        (HirExprKind::ArrayLen(x), HirExprKind::ArrayLen(y)) => same_expr(&x.receiver, &y.receiver),
        (HirExprKind::ArithBinary(x), HirExprKind::ArithBinary(y)) => {
            x.op == y.op
                && x.exactness.meaning == y.exactness.meaning
                && x.unified_ty == y.unified_ty
                && same_expr(&x.lhs, &y.lhs)
                && same_expr(&x.rhs, &y.rhs)
        }
        (HirExprKind::BitBinary(x), HirExprKind::BitBinary(y)) => {
            x.op == y.op && same_expr(&x.lhs, &y.lhs) && same_expr(&x.rhs, &y.rhs)
        }
        (HirExprKind::CmpBinary(x), HirExprKind::CmpBinary(y)) => {
            x.op == y.op && same_expr(&x.lhs, &y.lhs) && same_expr(&x.rhs, &y.rhs)
        }
        (HirExprKind::Unary(x), HirExprKind::Unary(y)) => {
            x.op == y.op && same_expr(&x.operand, &y.operand)
        }
        (HirExprKind::Cast(x), HirExprKind::Cast(y)) => {
            x.kind == y.kind && x.to == y.to && same_expr(&x.expr, &y.expr)
        }
        // Outside the grammar (or a mismatched pair): not provably the same
        // re-evaluation-free expression, so the fold is declined.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::BitOp;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{
        CallEffect, HirArithBinary, HirBitBinary, HirCallExpr, HirCallTarget, HirIndexExpr,
    };

    use super::*;

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), ty, kind)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        node(ty, HirExprKind::Local(LocalId::new(id)))
    }

    fn int(v: i128) -> HirExpr {
        node(HirType::I32, HirExprKind::IntLiteral(v))
    }

    fn call() -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: Span::new(0, 1),
                effect: CallEffect::default(),
            }),
        )
    }

    fn index_read(receiver: HirExpr, idx: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn index_lvalue(receiver: HirExpr, idx: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::default(),
            bytes: AccessBytes::default(),
        }
    }

    fn arr(id: u32) -> HirExpr {
        local(
            id,
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::default(),
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn test_fold_index_place_repeated_verbatim_becomes_compound() {
        // `a[i] = a[i] + 1` — the place is spelled twice over a grammar of
        // pure reads, so the second evaluation folds away and only `1`
        // survives as the compound's value.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = add(index_read(arr(1), local(2, HirType::I32)), int(1));
        let op = fold(&lv, &HirType::I32, &mut rhs);
        assert_eq!(op, Some(CompoundOp::Arith(ArithOp::Add)));
        assert!(matches!(rhs.kind, HirExprKind::IntLiteral(1)));
    }

    #[test]
    fn test_fold_nested_index_expression_becomes_compound() {
        // `count[seq[i]] = count[seq[i]] + 1` — the index is itself an
        // index read: pure, so the whole nested computation collapses to
        // one evaluation.
        let inner = || index_read(arr(2), local(3, HirType::I32));
        let lv = index_lvalue(arr(1), inner());
        let mut rhs = add(index_read(arr(1), inner()), int(1));
        assert_eq!(
            fold(&lv, &HirType::I32, &mut rhs),
            Some(CompoundOp::Arith(ArithOp::Add))
        );
    }

    #[test]
    fn test_fold_side_effecting_index_is_declined() {
        // `a[f()] = a[f()] + 1` — a plain `=` calls `f` twice and that is
        // the semantics; the call is outside the re-evaluation-free
        // grammar, so the fold must not fire.
        let lv = index_lvalue(arr(1), call());
        let mut rhs = add(index_read(arr(1), call()), int(1));
        assert_eq!(fold(&lv, &HirType::I32, &mut rhs), None);
        assert!(matches!(rhs.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn test_fold_different_index_is_declined() {
        // `a[i] = a[j] + 1` reads a different element than it writes.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = add(index_read(arr(1), local(3, HirType::I32)), int(1));
        assert_eq!(fold(&lv, &HirType::I32, &mut rhs), None);
    }

    #[test]
    fn test_fold_different_receiver_is_declined() {
        // `a[i] = b[i] + 1` reads a different array than it writes.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = add(index_read(arr(9), local(2, HirType::I32)), int(1));
        assert_eq!(fold(&lv, &HirType::I32, &mut rhs), None);
    }

    #[test]
    fn test_fold_place_on_the_right_is_declined() {
        // `a[i] = 1 + a[i]` puts the re-read after the other operand, so
        // folding it would move the load ahead of that operand. Only the
        // leftmost spelling folds.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = add(int(1), index_read(arr(1), local(2, HirType::I32)));
        assert_eq!(fold(&lv, &HirType::I32, &mut rhs), None);
    }

    #[test]
    fn test_fold_division_is_declined() {
        // The compound path hardcodes the signed witness and always emits
        // the divisor guard, so a `/` must keep its stand-alone lowering.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(index_read(arr(1), local(2, HirType::I32))),
                rhs: Box::new(int(2)),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::default(),
                exactness: Default::default(),
            }),
        );
        assert_eq!(fold(&lv, &HirType::I32, &mut rhs), None);
    }

    #[test]
    fn test_fold_non_numeric_element_is_declined() {
        // A `string` element would move its read inside the
        // read-modify-write and change the ownership traffic around it.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = add(index_read(arr(1), local(2, HirType::I32)), int(1));
        assert_eq!(fold(&lv, &HirType::String, &mut rhs), None);
    }

    #[test]
    fn test_fold_bitwise_place_becomes_compound() {
        // `mask[i] = mask[i] | bit` folds to `mask[i] |= bit`: every
        // operand already sits at the slot type, so both forms emit the
        // same `or`.
        let lv = index_lvalue(arr(1), local(2, HirType::I32));
        let mut rhs = node(
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                signedness: Default::default(),
                op: BitOp::Or,
                lhs: Box::new(index_read(arr(1), local(2, HirType::I32))),
                rhs: Box::new(local(4, HirType::I32)),
            }),
        );
        assert_eq!(
            fold(&lv, &HirType::I32, &mut rhs),
            Some(CompoundOp::Bit(BitOp::Or))
        );
        assert!(matches!(rhs.kind, HirExprKind::Local(id) if id == LocalId::new(4)));
    }

    #[test]
    fn test_fold_local_place_is_declined() {
        // `x = x + 1` on a bare binding recomputes no address, so it stays
        // a plain `Assign` — the shape the binding-oriented passes read.
        let lv = HirLValue::Local(LocalId::new(1));
        let mut rhs = add(local(1, HirType::I32), int(1));
        assert_eq!(fold(&lv, &HirType::I32, &mut rhs), None);
    }
}

/// The fold read through a whole program: the shapes a source spells, not the
/// hand-built HIR the unit tests above assemble.
#[cfg(test)]
mod source_fixtures {
    use axle_hir_core::ops::{BitOp, CompoundOp};

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

    use crate::tests::{analyze_code_uninlined, raised_codes};

    struct Count {
        matching: fn(&HirExpr) -> bool,
        hits: usize,
    }

    impl HirVisit for Count {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if (self.matching)(expr) {
                self.hits += 1;
            }
            walk_hir_expr(self, expr);
        }
    }

    fn user_function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .iter_user_functions()
            .find(|f| f.name == name)
            .expect("the fixture declares the function under test")
    }

    fn count_in_main(source: &str, matching: fn(&HirExpr) -> bool) -> usize {
        let program = analyze_code_uninlined(source);
        let mut count = Count { matching, hits: 0 };
        walk_hir_block(&mut count, &user_function(&program, "main").body);
        count.hits
    }

    fn is_compound(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Compound(_))
    }

    fn is_assign(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Assign(_))
    }

    fn is_call(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Call(_))
    }

    fn is_compound_of_literal_one(expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Compound(c) => matches!(c.value.kind, HirExprKind::IntLiteral(1)),
            _ => false,
        }
    }

    fn is_bit_and_compound(expr: &HirExpr) -> bool {
        matches!(&expr.kind, HirExprKind::Compound(c) if c.op == CompoundOp::Bit(BitOp::And))
    }

    #[test]
    fn test_rmw_mistyped_repeat_still_refused_e0001() {
        // The fold runs after the assignability gate, so a repeated place whose
        // value does not fit the slot is refused rather than rebuilt into a compound
        // that would hide the mismatch.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] = a[i] + 2.5; \
                      }";
        let found = raised_codes(source);
        assert!(
            found.contains(&"E0001"),
            "a repeated place assigned a `f64` into `i32` must be refused with E0001, got {found:?}"
        );
    }

    #[test]
    fn test_rmw_repeated_index_read_folds_to_one_compound() {
        // `a[i] = a[i] + 1` spells one place twice over pure reads, so the fold
        // leaves a single compound and no plain assignment.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] = a[i] + 1; \
                      }";
        assert_eq!(count_in_main(source, is_compound), 1);
        assert_eq!(count_in_main(source, is_assign), 0);
    }

    #[test]
    fn test_rmw_folded_value_is_the_operand_alone() {
        // The compound keeps only the right operand of the binary; a fold that kept
        // the whole `a[i] + 1` would re-read the element it was meant to drop.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] = a[i] + 1; \
                      }";
        assert_eq!(count_in_main(source, is_compound_of_literal_one), 1);
    }

    #[test]
    fn test_rmw_side_effecting_index_keeps_both_calls() {
        // `a[f()] = a[f()] + 1` calls `f` twice under a plain `=`; folding would
        // drop one of the two observable calls.
        let source = "fn f() : i32 { return 1; } \
                      fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          a[f()] = a[f()] + 1; \
                      }";
        assert_eq!(count_in_main(source, is_assign), 1);
        assert_eq!(count_in_main(source, is_call), 2);
    }

    #[test]
    fn test_rmw_different_index_stays_a_plain_assign() {
        // `a[i] = a[j] + 1` reads a different element than it writes, so it is not
        // the read-modify-write idiom.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          let j : i32 = 2; \
                          a[i] = a[j] + 1; \
                      }";
        assert_eq!(count_in_main(source, is_assign), 1);
        assert_eq!(count_in_main(source, is_compound), 0);
    }

    #[test]
    fn test_rmw_division_stays_a_plain_assign() {
        // Division is excluded from the fold: its compound form would hardcode the
        // signed witness and the divisor guard.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] = a[i] / 2; \
                      }";
        assert_eq!(count_in_main(source, is_assign), 1);
        assert_eq!(count_in_main(source, is_compound), 0);
    }

    #[test]
    fn test_rmw_place_on_the_right_stays_a_plain_assign() {
        // `a[i] = 1 + a[i]` re-reads the place after another operand; folding it
        // would move the load ahead of that operand.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] = 1 + a[i]; \
                      }";
        assert_eq!(count_in_main(source, is_assign), 1);
        assert_eq!(count_in_main(source, is_compound), 0);
    }

    #[test]
    fn test_rmw_local_binding_stays_a_plain_assign() {
        // A bare binding is its own slot and recomputes no address, so `x = x + 1`
        // keeps the `Assign` shape the binding-oriented passes read.
        let source = "fn main() : void { var x : i32 = 1; x = x + 1; }";
        assert_eq!(count_in_main(source, is_assign), 1);
        assert_eq!(count_in_main(source, is_compound), 0);
    }

    #[test]
    fn test_rmw_bitwise_repeated_index_read_folds_to_bit_compound() {
        // `a[i] = a[i] & 3` has the same single-evaluation shape as the arithmetic
        // family and must fold into the bitwise compound with the same operator.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] = a[i] & 3; \
                      }";
        assert_eq!(count_in_main(source, is_bit_and_compound), 1);
        assert_eq!(count_in_main(source, is_assign), 0);
    }
}
