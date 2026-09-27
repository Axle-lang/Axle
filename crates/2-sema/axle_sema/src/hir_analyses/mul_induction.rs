//! Trip bound for a loop whose induction variable is **multiplied**, not
//! incremented — the capacity-doubling shape every growable buffer ends
//! up spelling:
//!
//! ```text
//! let newcap : i64 = self.cap;
//! if (newcap < 16) { newcap = 16; }     // the positivity floor
//! while (newcap < need) {
//!     newcap = newcap * 2;
//! }
//! ```
//!
//! [`super::trip_count`] bounds an additive `for x of lo..hi`; this
//! module answers the multiplicative case for it. The two facts that make
//! a bound possible are a **factor** of at least two and a **positive**
//! entry value, and the second is the one that cannot be skipped: from
//! `0`, `x * 2` never moves and the loop does not terminate at all, so
//! "at most 63" would be false rather than loose. That is why a factor
//! alone proves nothing, and why the floor idiom above is recognised — it
//! is where the real programs get their positivity from (`StringBuilder`'s
//! `_reserve` reads its entry value from a field, so no literal
//! initialiser is available to read it off).
//!
//! # What is proven
//!
//! With an entry value `v0 >= 1` and a factor `F >= 2`, the induction
//! variable after `t` iterations is `v0 * F^t`. A terminating execution
//! must reach the exit test before that value leaves its own integer type,
//! so `t` is at most the number of times `v0` can be multiplied by `F`
//! within that type — 58 for `v0 = 16`, `F = 2`, `i64`; 62 for the
//! weakest `v0 = 1`.
//!
//! The bound is loose against the truth (a real `_reserve` doubles once
//! or twice), and that is adequate for what consumes it: the back-edge
//! `!prof` weight, whose alternative is the unclassified default of 1024.
//! `AtMost(58)` is an order of magnitude closer to the truth than that
//! default, and the weight mechanism only ever makes a loop *less* hot
//! than unclassified (`branch_weights::loop_backedge_weight` saturates),
//! so a loose bound cannot make a loop look hotter than it did before this
//! module existed.
//!
//! # Which way conservative runs
//!
//! Every unproven condition returns [`HirTripCount::Unknown`] — the weight
//! the loop already carried, never a claim. The one execution the bound
//! does not describe is a loop that never exits (an induction variable
//! that overflows its type and wraps): that program takes the back-edge
//! forever whatever weight it carries, and `trip_count` feeds branch
//! metadata only, so a wrong weight cannot miscompile — it can only
//! misplace an optimisation.
//!
//! # Why the multiply is matched as a shift too
//!
//! `hir_passes::strength_reduce` runs before the analyses and has already
//! rewritten `newcap * 2` into `newcap << 1` by the time this sees a body
//! (verified on `--emit=hir`). Matching only [`ArithOp::Mul`] would be a
//! prover that never meets its own motivating case.

use std::collections::HashMap;
use std::num::NonZeroU32;

use axle_hir::{
    ArithOp, BitOp, CmpOp, HirBlock, HirExpr, HirExprKind, HirIfStmt, HirLValue, HirStmt,
    HirStmtKind, HirTripCount, HirType, HirWhileStmt, LocalId,
};

/// The trip bound of `w`, given the statement immediately preceding it
/// (where the positivity proof lives) and the enclosing function's local
/// types (where the overflow ceiling comes from).
///
/// [`HirTripCount::Unknown`] unless all four hold: the exit test compares
/// one local upwards, the body is exactly that local's multiplication by a
/// literal factor of at least two, the entry value is proven positive, and
/// the local has an integer type whose maximum bounds the progression.
pub(super) fn while_trip_count(
    w: &HirWhileStmt,
    preceding: Option<&HirStmt>,
    local_tys: &HashMap<LocalId, HirType>,
) -> HirTripCount {
    let Some(var) = upward_test_local(&w.condition) else {
        return HirTripCount::Unknown;
    };
    let Some(factor) = sole_multiplicative_update(&w.body, var) else {
        return HirTripCount::Unknown;
    };
    let Some(entry) = positive_entry_value(preceding, var) else {
        return HirTripCount::Unknown;
    };
    let Some(ty_max) = int_type_max(local_tys.get(&var)) else {
        return HirTripCount::Unknown;
    };
    let steps = multiplications_within(entry, factor, ty_max);
    HirTripCount::AtMost(NonZeroU32::new(steps).unwrap_or(NonZeroU32::MIN))
}

/// The local an exit test compares *upwards* — `x < e` / `x <= e`, so a
/// growing `x` moves towards leaving the loop. Any other shape (the local
/// on the right, a downward comparison, a compound condition) is not a
/// growth test this module reasons about.
fn upward_test_local(cond: &HirExpr) -> Option<LocalId> {
    let HirExprKind::CmpBinary(c) = &cond.kind else {
        return None;
    };
    if !matches!(c.op, CmpOp::Less | CmpOp::LessEq) {
        return None;
    }
    match c.lhs.kind {
        HirExprKind::Local(id) => Some(id),
        _ => None,
    }
}

/// The literal factor `var` is multiplied by, when the body is **exactly**
/// `var = var * K` (or the `var << S` shift `strength_reduce` leaves
/// behind) with a factor of at least two.
///
/// The single-statement requirement is what makes "the only write to
/// `var`" checkable by inspection rather than by an escape analysis: a
/// body doing anything else — a second update, a nested loop, a call that
/// could write through a captured reference — is left unclassified. That
/// is the shape the growable buffers actually have.
fn sole_multiplicative_update(body: &HirBlock, var: LocalId) -> Option<u32> {
    let (target, value) = assigned_local(sole_expression(body)?)?;
    if target != var {
        return None;
    }
    scaling_factor(value, var)
}

/// The one expression a block consists of, wherever sema parked it.
///
/// A block's last expression is **not** in `stmts`: lowering leaves it in
/// `result`, so `while (c) { x = x << 1; }` arrives as an empty statement
/// list with the assignment as the block's value. Reading only `stmts`
/// makes every recogniser here answer "no" on every real loop while its
/// hand-built unit tests pass — the failure mode `ctor_init` already paid
/// for (see `CLAUDE.md`).
fn sole_expression(block: &HirBlock) -> Option<&HirExpr> {
    match (&block.stmts[..], &block.result) {
        ([], Some(result)) => Some(result),
        ([only], None) => match &only.kind {
            HirStmtKind::Expression(e) => Some(e),
            _ => None,
        },
        _ => None,
    }
}

/// `(target local, assigned value)` when `e` is `local = value`.
fn assigned_local(e: &HirExpr) -> Option<(LocalId, &HirExpr)> {
    let HirExprKind::Assign(a) = &e.kind else {
        return None;
    };
    match a.target {
        HirLValue::Local(id) => Some((id, &a.value)),
        _ => None,
    }
}

/// The literal factor in `var * K` / `K * var` / `var << S`, when it is at
/// least two. A factor of one never moves the variable; zero or a negative
/// factor leaves the positive progression the bound is derived from.
fn scaling_factor(value: &HirExpr, var: LocalId) -> Option<u32> {
    match &value.kind {
        HirExprKind::ArithBinary(a) if matches!(a.op, ArithOp::Mul) => {
            let k = if is_local(&a.lhs, var) {
                a.rhs.as_int_literal()?
            } else if is_local(&a.rhs, var) {
                a.lhs.as_int_literal()?
            } else {
                return None;
            };
            u32::try_from(k).ok().filter(|k| *k >= 2)
        }
        // `strength_reduce` has already turned `x * 2` into `x << 1`.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            if !is_local(&b.lhs, var) {
                return None;
            }
            let s = b.rhs.as_int_literal()?;
            let s = u32::try_from(s).ok().filter(|s| (1..=30).contains(s))?;
            Some(1u32 << s)
        }
        _ => None,
    }
}

fn is_local(e: &HirExpr, var: LocalId) -> bool {
    matches!(e.kind, HirExprKind::Local(id) if id == var)
}

/// The proven-positive value `var` holds on entry to the loop.
///
/// Two shapes carry that proof, and both must sit in the statement
/// *immediately* before the loop, so that nothing can write `var` in
/// between:
///
/// - `if (var < K) { var = K; }` with `K >= 1` — the capacity floor. Both
///   paths leave `var >= K`: the then-branch by assignment, the
///   fall-through because the test failed. That negated test is the whole
///   proof, which is why the `else`-less shape is required — an `else` arm
///   could assign anything.
/// - `let var : T = K;` with `K >= 1` — a positive literal binding.
fn positive_entry_value(preceding: Option<&HirStmt>, var: LocalId) -> Option<i128> {
    match &preceding?.kind {
        HirStmtKind::If(i) => floor_value(i, var),
        HirStmtKind::VariableDecl(d) if d.local == var => {
            d.init.as_ref()?.as_int_literal().filter(|k| *k >= 1)
        }
        _ => None,
    }
}

/// The floor `K` of an `if (var < K) { var = K; }` — `None` for any other
/// `if`, including one carrying an `else` arm, one whose body is not that
/// single assignment, and one whose floor is not positive.
fn floor_value(i: &HirIfStmt, var: LocalId) -> Option<i128> {
    if i.else_arm.is_some() {
        return None;
    }
    let HirExprKind::CmpBinary(c) = &i.condition.kind else {
        return None;
    };
    if !matches!(c.op, CmpOp::Less) || !is_local(&c.lhs, var) {
        return None;
    }
    let floor = c.rhs.as_int_literal()?;
    let (target, value) = assigned_local(sole_expression(&i.then_block)?)?;
    if target != var || value.as_int_literal()? != floor {
        return None;
    }
    Some(floor).filter(|k| *k >= 1)
}

/// How many times `entry` can be multiplied by `factor` while staying
/// within `ty_max` — the iteration count a terminating execution cannot
/// exceed. Repeated multiplication rather than a logarithm, so there is no
/// rounding direction to get wrong.
fn multiplications_within(entry: i128, factor: u32, ty_max: i128) -> u32 {
    let mut value = entry;
    let mut steps = 0u32;
    while let Some(next) = value.checked_mul(i128::from(factor)) {
        if next > ty_max {
            break;
        }
        value = next;
        steps += 1;
    }
    // A body that never runs still visits the header once, and `AtMost(1)`
    // is the smallest bound this enum can spell.
    steps.max(1)
}

/// The largest value an integer type holds — the ceiling the induction
/// variable cannot pass without leaving its own type.
/// The largest value an integer type can hold.
///
/// One line over [`axle_common::IntKind`] — the window this asks for is the
/// same one the interval domain and the literal-range check read, and a second
/// table would be a second answer to it.
fn int_type_max(ty: Option<&HirType>) -> Option<i128> {
    ty?.int_kind().map(|k| k.max())
}

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, BitOp, HirArithBinary, HirAssignExpr, HirBitBinary, HirCmpBinary, HirElse,
        HirNodeId, HirVariableDecl,
    };

    use super::*;

    /// The induction variable under test.
    const VAR: LocalId = LocalId(0);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn lit(n: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    fn local(id: LocalId) -> HirExpr {
        expr(HirExprKind::Local(id))
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        )
    }

    fn assign(target: LocalId, value: HirExpr) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(target),
            value: Box::new(value),
        }))
    }

    fn mul(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Mul,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: Default::default(),
            exactness: Default::default(),
        }))
    }

    fn shl(lhs: HirExpr, shift: i128) -> HirExpr {
        expr(HirExprKind::BitBinary(HirBitBinary {
            signedness: Default::default(),
            op: BitOp::Shl,
            lhs: Box::new(lhs),
            rhs: Box::new(lit(shift)),
        }))
    }

    /// A block whose single expression sits in `result` — the shape
    /// lowering actually produces for `{ x = x * 2; }`. Building it as
    /// `stmts` instead is what let the recogniser pass its unit tests
    /// while never firing on a real loop.
    fn tail_block(e: HirExpr) -> HirBlock {
        let mut b = HirBlock::new(Vec::new(), Span::dummy());
        b.result = Some(Box::new(e));
        b
    }

    /// `if (x < floor) { x = floor; }` — the positivity proof.
    fn floor_stmt(floor: i128) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cmp(CmpOp::Less, local(VAR), lit(floor)),
                then_block: tail_block(assign(VAR, lit(floor))),
                else_arm: None,
            }),
            Span::dummy(),
        )
    }

    fn while_loop(body: HirBlock) -> HirWhileStmt {
        HirWhileStmt {
            condition: cmp(CmpOp::Less, local(VAR), local(LocalId(1))),
            body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }
    }

    fn i64_var() -> HashMap<LocalId, HirType> {
        HashMap::from([(VAR, HirType::I64)])
    }

    fn bound(w: &HirWhileStmt, preceding: Option<&HirStmt>) -> HirTripCount {
        while_trip_count(w, preceding, &i64_var())
    }

    /// `16` doubled stays in `i64` for 58 more steps (`16 * 2^58` fits,
    /// `16 * 2^59` does not).
    #[test]
    fn test_mul_induction_floor_of_16_bounds_the_doubling_loop() {
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        assert_eq!(
            bound(&w, Some(&floor_stmt(16))),
            HirTripCount::AtMost(NonZeroU32::new(58).expect("58 is non-zero"))
        );
    }

    /// The form the analyses actually meet: `strength_reduce` has already
    /// rewritten the multiply into a shift.
    #[test]
    fn test_mul_induction_recognises_the_strength_reduced_shift() {
        let w = while_loop(tail_block(assign(VAR, shl(local(VAR), 1))));
        assert_eq!(
            bound(&w, Some(&floor_stmt(16))),
            HirTripCount::AtMost(NonZeroU32::new(58).expect("58 is non-zero"))
        );
    }

    /// No floor, no proof: from `0` the multiplication never moves and the
    /// loop does not terminate, so no bound may be claimed.
    #[test]
    fn test_mul_induction_without_a_positivity_proof_is_unknown() {
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        assert_eq!(bound(&w, None), HirTripCount::Unknown);
    }

    /// A floor of `0` proves nothing — it is exactly the value that makes
    /// the loop run forever.
    #[test]
    fn test_mul_induction_floor_of_zero_is_unknown() {
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        assert_eq!(bound(&w, Some(&floor_stmt(0))), HirTripCount::Unknown);
    }

    /// A positive literal binding is the other accepted proof.
    #[test]
    fn test_mul_induction_positive_literal_init_bounds_the_loop() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: VAR,
                name: "cap".into(),
                ty: HirType::I64,
                init: Some(lit(1)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        assert_eq!(
            bound(&w, Some(&decl)),
            HirTripCount::AtMost(NonZeroU32::new(62).expect("62 is non-zero"))
        );
    }

    /// A factor of one never moves the variable, so the loop is not
    /// bounded by this reasoning at all.
    #[test]
    fn test_mul_induction_factor_of_one_is_unknown() {
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(1)))));
        assert_eq!(bound(&w, Some(&floor_stmt(16))), HirTripCount::Unknown);
    }

    /// A body that also does something else may write the induction
    /// variable out of this recogniser's sight.
    #[test]
    fn test_mul_induction_body_with_a_second_statement_is_unknown() {
        let mut body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(assign(LocalId(2), lit(7))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        body.result = Some(Box::new(assign(VAR, mul(local(VAR), lit(2)))));
        let w = while_loop(body);
        assert_eq!(bound(&w, Some(&floor_stmt(16))), HirTripCount::Unknown);
    }

    /// A downward exit test is not a growth test: multiplying up moves
    /// away from the exit, so the progression proves nothing.
    #[test]
    fn test_mul_induction_downward_test_is_unknown() {
        let mut w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        w.condition = cmp(CmpOp::Greater, local(VAR), local(LocalId(1)));
        assert_eq!(bound(&w, Some(&floor_stmt(16))), HirTripCount::Unknown);
    }

    /// A narrower type has a nearer ceiling, so the same floor and factor
    /// bound it sooner — the ceiling is read from the variable's own type,
    /// never assumed to be `i64`.
    #[test]
    fn test_mul_induction_i32_variable_is_bounded_by_its_own_type() {
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        let tys = HashMap::from([(VAR, HirType::I32)]);
        assert_eq!(
            while_trip_count(&w, Some(&floor_stmt(16)), &tys),
            HirTripCount::AtMost(NonZeroU32::new(26).expect("26 is non-zero"))
        );
    }

    /// The `if` shape must be the floor idiom and nothing else: an `else`
    /// arm can assign anything, so the fall-through fact is gone.
    #[test]
    fn test_mul_induction_floor_with_an_else_arm_is_unknown() {
        let HirStmtKind::If(mut i) = floor_stmt(16).kind else {
            panic!("floor_stmt builds an If");
        };
        i.else_arm = Some(HirElse::Block(tail_block(assign(VAR, lit(0)))));
        let preceding = HirStmt::new(HirStmtKind::If(i), Span::dummy());
        let w = while_loop(tail_block(assign(VAR, mul(local(VAR), lit(2)))));
        assert_eq!(bound(&w, Some(&preceding)), HirTripCount::Unknown);
    }
}
