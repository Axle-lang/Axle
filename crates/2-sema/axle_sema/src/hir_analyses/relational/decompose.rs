//! Condition decomposition for the relational bounds pass — the *policy* layer
//! that reads an HIR comparison and decides which difference constraint it
//! proves. It sits on top of the term vocabulary ([`crate::hir_analyses::relational::terms`]): it maps an
//! operand to an affine `term + offset`, threads `&&` / `||` / `!` by their
//! truth tables, and folds a comparison into keyed `(DiffKey, MaxBound)` edges.
//!
//! Nothing here stamps HIR or touches the kernel state; it only produces the
//! seed edges the CFG walk ([`crate::hir_analyses::relational::cfg`]) attaches to nodes. Every shape it
//! cannot turn into a sound `≤` bound contributes nothing — never a wrong edge.

use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirExprKind};
use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::terms::{KeyMap, Place, Rel, Term};

/// Map a comparison / assignment operand to an affine `term + off` — the shape
/// the relational domain reasons over. A bare binding or `place.length` is
/// `(term, 0)`; an integer literal `k` is `(Zero, k)` (so `i < 5` and `i >= 1`
/// become difference bounds against κ0); `term ± k` carries the constant into
/// the offset (`n - 1`, `a.length - 1`). Anything else (a call, a field, `k*i`)
/// is untracked (`None`).
pub(super) fn operand_affine(e: &HirExpr) -> Option<(Term, i128)> {
    if let Some(t) = bare_term(e) {
        return Some((t, 0));
    }
    match &peel_widening_int_cast(e).kind {
        HirExprKind::IntLiteral(k) => Some((Term::Zero, *k)),
        HirExprKind::ArithBinary(b) => match b.op {
            ArithOp::Add => {
                if let (Some(t), Some(k)) = (bare_term(&b.lhs), int_lit(&b.rhs)) {
                    return Some((t, k));
                }
                if let (Some(k), Some(t)) = (int_lit(&b.lhs), bare_term(&b.rhs)) {
                    return Some((t, k));
                }
                None
            }
            // `term - k`; a `- i64::MIN` offset overflows on negation, dropped.
            ArithOp::Sub => {
                let (Some(t), Some(k)) = (bare_term(&b.lhs), int_lit(&b.rhs)) else {
                    return None;
                };
                k.checked_neg().map(|neg| (t, neg))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A quotient of `(base + off)` by a literal, returned as the dividend's affine
/// form `(base, off)`.
///
/// Both spellings of the division are accepted, as [`product_operand`] accepts
/// both spellings of the scale: `(base + off) / k` for a positive literal `k`,
/// and `(base + off) >> s` for a non-negative literal `s`, which for a
/// non-negative dividend *is* the division by `2^s`. Matching only `/` would
/// make the bound depend on how the source spelt a halving — not a property of
/// the program, and the shift is the spelling the hash-probe and midpoint
/// idioms use.
///
/// The bound `0 <= (base+off)/k <= base+off` this feeds
/// ([`crate::hir_analyses::relational::consume::close_quotients`]) holds only
/// for a non-negative dividend — truncation toward zero makes `q/k >= q` when
/// `q < 0` — so the consumer gates it on a proven `base + off >= 0`. That gate
/// is also what makes the two shift flavours interchangeable here: `ashr` and
/// `lshr` compute the same value on a non-negative operand, and a negative one
/// never reaches the tighten. The sift-parent index `parent = (i - 1) / 2`
/// (`< i`, `>= 0` under `i >= 1`) is the motivating shape.
///
/// A non-positive or non-literal divisor, and a negative shift count (UB in
/// LLVM), are not quotients here.
pub(super) fn quotient_operand(e: &HirExpr) -> Option<(Term, i128)> {
    match &e.kind {
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Div) => {
            // A positive divisor (`k >= 1`): `q / k` lies in `[0, q]` for
            // `q >= 0`. A divisor `<= 0` (or non-literal) flips or breaks the
            // bound — rejected.
            if int_lit(&b.rhs)? < 1 {
                return None;
            }
            operand_affine(&b.lhs)
        }
        // A right shift by a literal is the same quotient written differently:
        // for a non-negative dividend, `q >> k` **is** `q / 2^k`, so it lies in
        // `[0, q]` under exactly the premise `close_quotients` already checks.
        // Recognising only `/` would make the bound depend on how the source
        // spelt a halving, which is not a property of the program — and the
        // shift is the spelling every hash-probe and midpoint idiom uses.
        //
        // Both shift flavours qualify and for the same reason: the premise
        // gates them to a non-negative dividend, where `ashr` and `lshr`
        // compute the same value. A negative one never reaches the tighten.
        // A negative shift count is UB in LLVM, so it is refused here rather
        // than reasoned about.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shr | BitOp::Ushr) => {
            if int_lit(&b.rhs)? < 0 {
                return None;
            }
            operand_affine(&b.lhs)
        }
        _ => None,
    }
}

/// Which extremum a selection computes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    /// Below both operands.
    Min,
    /// Above both operands.
    Max,
}

/// A ternary that selects an extremum **of its own comparison's operands**,
/// as `(then_arm, else_arm, which)`.
///
/// The shape has to close on itself to be an extremum: the comparison's two
/// sides and the two arms must be the same pair, in the orientation the
/// operator names. `a < b ? a : b` is a minimum; swap the arms and it is a
/// maximum; compare one pair and select from another and it is neither, which
/// is why the arms are matched *against the operands* rather than counted.
/// That matching is what a consumer's soundness rests on — a maximum handed
/// the minimum's edges claims `target <= b` for the larger of the two.
///
/// Equality-inclusive operators (`<=`, `>=`) pick the same value as their
/// strict forms whenever the operands differ, and either one when they are
/// equal — an extremum in both cases, so both are accepted.
///
/// Borrows rather than clones: this runs on every assignment the CFG walk
/// visits, and the answer is a shape verdict about subtrees the caller
/// already holds.
pub(super) fn selection_operands(e: &HirExpr) -> Option<(&HirExpr, &HirExpr, Selection)> {
    let HirExprKind::Ternary(c) = &e.kind else {
        return None;
    };
    let HirExprKind::CmpBinary(cmp) = &c.cond.kind else {
        return None;
    };
    let then_is_lhs = same_operand(&c.then_expr, &cmp.lhs) && same_operand(&c.else_expr, &cmp.rhs);
    let then_is_rhs = same_operand(&c.then_expr, &cmp.rhs) && same_operand(&c.else_expr, &cmp.lhs);
    // The `then` arm takes the side the operator's true-branch names, or the
    // other one. Anything else (an unrelated condition, a mismatched pair, an
    // equality test) names no extremum.
    let kind = match (cmp.op, then_is_lhs, then_is_rhs) {
        (CmpOp::Less | CmpOp::LessEq, true, _) => Selection::Min,
        (CmpOp::Less | CmpOp::LessEq, _, true) => Selection::Max,
        (CmpOp::Greater | CmpOp::GreaterEq, true, _) => Selection::Max,
        (CmpOp::Greater | CmpOp::GreaterEq, _, true) => Selection::Min,
        _ => return None,
    };
    Some((&c.then_expr, &c.else_expr, kind))
}

/// Whether two operands name the same tracked term with the same offset — the
/// identity check [`selection_operands`] closes its shape on.
fn same_operand(a: &HirExpr, b: &HirExpr) -> bool {
    match (operand_affine(a), operand_affine(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// A product `base * k + c` — the scaled, offset form of a tracked term,
/// returned as `(base, k, c)` with `k >= 1` and `c >= 0`.
///
/// Both spellings of the scale are accepted, because the front end produces
/// both: `base * k` and `base << s` (which *is* `base * 2^s`; the shift is what
/// `2 * i` actually lowers to, so matching only the multiply saw nothing on the
/// shape this exists for). A bare `base * k` with no offset is `c = 0`.
///
/// The bound this feeds ([`crate::hir_analyses::relational::consume::close_products`])
/// is `target >= base + c >= 0`, sound only for a non-negative, non-overflowing
/// base — both gates are the consumer's, since only the solved state can
/// discharge them. A negative `k` or `c` would invert the relation and is
/// refused here; a shift wide enough to overflow `i64` is refused for the same
/// reason.
pub(super) fn product_operand(e: &HirExpr) -> Option<(Term, i128, i128)> {
    // `X + c` / `c + X`, where `X` is the scaled part. A bare scale is `c = 0`.
    if let HirExprKind::ArithBinary(b) = &peel_widening_int_cast(e).kind {
        if matches!(b.op, ArithOp::Add) {
            if let (Some((t, k)), Some(c)) = (scaled_term(&b.lhs), int_lit(&b.rhs)) {
                return (c >= 0).then_some((t, k, c));
            }
            if let (Some(c), Some((t, k))) = (int_lit(&b.lhs), scaled_term(&b.rhs)) {
                return (c >= 0).then_some((t, k, c));
            }
            return None;
        }
    }
    scaled_term(e).map(|(t, k)| (t, k, 0))
}

/// `base * k` / `k * base` / `base << s`, as `(base, k)` with `k >= 1`.
fn scaled_term(e: &HirExpr) -> Option<(Term, i128)> {
    match &peel_widening_int_cast(e).kind {
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            if let (Some(t), Some(k)) = (bare_term(&b.lhs), int_lit(&b.rhs)) {
                return (k >= 1).then_some((t, k));
            }
            let (Some(k), Some(t)) = (int_lit(&b.lhs), bare_term(&b.rhs)) else {
                return None;
            };
            (k >= 1).then_some((t, k))
        }
        // `base << s` is `base * 2^s`. A shift at or past the i64 width has no
        // multiplier this domain can name (and is UB-adjacent), so it is refused
        // rather than saturated.
        HirExprKind::BitBinary(b) if matches!(b.op, axle_hir::BitOp::Shl) => {
            let (t, s) = (bare_term(&b.lhs)?, int_lit(&b.rhs)?);
            (0..63).contains(&s).then(|| (t, 1i128 << s))
        }
        _ => None,
    }
}

/// A bare tracked term — a binding, `self.field`, or a `.length`, with no
/// offset. Not a literal (which is `(Zero, k)` via [`operand_affine`]).
/// Peel **value-preserving** integer casts (target width >= source width) off
/// `e`, so a relation stated across one is still seen.
///
/// Every integer type here is signed, so a widening or same-width cast leaves
/// both the value and its ordering untouched: `i < (n as i64)` relates exactly
/// the terms `i` and `n`. A *narrowing* cast can wrap to a different — even
/// negative — value, changing the comparison, so it is left in place and the
/// caller simply fails to recognise the operand. That direction is the safe one:
/// an unrecognised operand drops a fact, and a dropped fact only keeps a check.
///
/// Not peeling at all was a silent hole rather than a conservative choice: every
/// container guard is written `(index as i64) >= self.len`, so the relation
/// between the index and the length was never recorded — indistinguishable, from
/// the outside, from a relation that failed to prove.
pub(super) fn peel_widening_int_cast(e: &HirExpr) -> &HirExpr {
    let HirExprKind::Cast(c) = &e.kind else {
        return e;
    };
    // `fits_in`, not `outer >= inner`: `u64 as i64` is a cast between two
    // 64-bit types that changes the value of everything above `i64::MAX`, so
    // a width comparison would peel a cast that does not preserve the term.
    match (e.ty.int_kind(), c.expr.ty.int_kind()) {
        (Some(outer), Some(inner)) if inner.fits_in(outer) => peel_widening_int_cast(&c.expr),
        _ => e,
    }
}

fn bare_term(e: &HirExpr) -> Option<Term> {
    match &peel_widening_int_cast(e).kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        HirExprKind::Field(f) if is_self(&f.receiver) => Some(Term::Field(f.index)),
        // A field of an arbitrary bare place (`arr.count`) — the place-rooted term.
        HirExprKind::Field(f) => place_of(&f.receiver).map(|p| Term::PlaceField(p, f.index)),
        HirExprKind::ArrayLen(l) => len_term_of(&l.receiver),
        _ => None,
    }
}

/// `true` when `e` is the `self` receiver — a `SelfExpr`, or (as sema actually
/// lowers a method/constructor body) the implicit self parameter, which is
/// always `Param(0)`. `self.field` on this receiver is tracked; a field on any
/// other object is not (its key would not be coarse-stable). In a *free*
/// function `Param(0)` is an ordinary argument, so its fields may be recorded
/// too — harmless: a free function is never grouped into a class, so it gets no
/// invariant, and without one a field access never elides.
pub(super) fn is_self(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::SelfExpr => true,
        HirExprKind::Param(id) => id.0 == 0,
        _ => false,
    }
}

/// The terms of an `X & Y` that could bound the result — one per side that names
/// a term the domain tracks.
///
/// A bitwise AND only clears bits, so `X & M` lies in `[0, M]` whenever `M ≥ 0`,
/// **whatever** `X` is. That makes either side a candidate, and it is the
/// consumer that picks: [`consume::close_masks`] adds the bound only for a
/// candidate the state proves non-negative, so offering both costs nothing and
/// misses nothing.
///
/// Both sides rather than a self-field only, because the mask routinely arrives
/// through a local: `let m = self.mask; … h & m`. The copy's equality edge
/// (`m == self.mask`, seeded by [`super::seed`]) is what carries `m ≥ 0` from the
/// class invariant, and the same edge is what a rebind of `self.mask` kills — so
/// an alias that goes stale severs the chain instead of outliving it.
pub(super) fn mask_operands(e: &HirExpr) -> Vec<Term> {
    let HirExprKind::BitBinary(b) = &e.kind else {
        return Vec::new();
    };
    if !matches!(b.op, axle_hir::BitOp::And) {
        return Vec::new();
    }
    [bare_term(&b.lhs), bare_term(&b.rhs)]
        .into_iter()
        .flatten()
        .collect()
}

/// The length term of an array expression: `Len(Place)` for a bare
/// local/param buffer, `FieldLen(idx)` for a self-rooted buffer field
/// (`self.keys.length`). `None` for any other receiver shape.
pub(super) fn len_term_of(e: &HirExpr) -> Option<Term> {
    match &e.kind {
        HirExprKind::Field(f) if is_self(&f.receiver) => Some(Term::FieldLen(f.index)),
        // A buffer field of an arbitrary bare place (`arr.data`) — its length is
        // the place-rooted `PlaceFieldLen`, so `arr.data[i]` becomes trackable.
        HirExprKind::Field(f) => place_of(&f.receiver).map(|p| Term::PlaceFieldLen(p, f.index)),
        _ => place_of(e).map(Term::Len),
    }
}

/// The integer literal value of `e`, if it is one.
fn int_lit(e: &HirExpr) -> Option<i128> {
    match &e.kind {
        HirExprKind::IntLiteral(k) => Some(*k),
        _ => None,
    }
}

/// A comparison / equality operand that is a bare term with no offset (a plain
/// binding or `.length`). Used where only the identity matters — the AddrOf
/// write scan and the `l == t` equality target.
pub(super) fn operand_term(e: &HirExpr) -> Option<Term> {
    match operand_affine(e) {
        Some((t, 0)) => Some(t),
        _ => None,
    }
}

/// The bare binding an array-length receiver names, or `None` for a field /
/// call / index receiver (whose length key would not be coarse-stable).
pub(super) fn place_of(e: &HirExpr) -> Option<Place> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Place::Local(id.0)),
        HirExprKind::Param(id) => Some(Place::Param(id.0)),
        _ => None,
    }
}

/// The `Local`/`Param` a term names, if any — used to test whether a
/// comparison operand is a bare binding an index can be.
pub(super) fn term_binding(t: Term) -> Option<Term> {
    matches!(t, Term::Local(_) | Term::Param(_)).then_some(t)
}

/// Decompose a boolean condition, assumed to hold with truth value `truth`,
/// into the difference constraints it proves. Handles the comparison operators
/// directly and threads `&&` / `||` / `!` by their truth tables. A shape it
/// cannot turn into a `≤` bound (`==` on the false edge, an operand that is not
/// a term) contributes nothing — never an unsound relation.
pub(super) fn decompose(cond: &HirExpr, truth: bool, out: &mut Vec<Rel>) {
    match &cond.kind {
        HirExprKind::CmpBinary(b) => {
            let (Some(a), Some(c)) = (operand_affine(&b.lhs), operand_affine(&b.rhs)) else {
                return;
            };
            cmp_facts(b.op, a, c, truth, out);
        }
        HirExprKind::LogicBinary(b) => match (b.op, truth) {
            // `x && y` is true ⟹ both hold; false ⟹ nothing (either may fail).
            (axle_hir::LogicOp::And, true) => {
                decompose(&b.lhs, true, out);
                decompose(&b.rhs, true, out);
            }
            // `x || y` is false ⟹ both fail; true ⟹ nothing.
            (axle_hir::LogicOp::Or, false) => {
                decompose(&b.lhs, false, out);
                decompose(&b.rhs, false, out);
            }
            _ => {}
        },
        HirExprKind::Unary(u) if matches!(u.op, axle_hir::UnaryOp::LogicalNot) => {
            decompose(&u.operand, !truth, out);
        }
        _ => {}
    }
}

/// The difference constraints a comparison `(a + oa) OP (c + oc)` proves under
/// `truth`. The constant offsets fold into the bound: `a + oa < c + oc` is
/// `a − c ≤ (oc − oa) − 1`; a non-strict `≤` drops the `− 1`; the reversed
/// operand order mirrors it. `==` proves both directions only when true, `!=`
/// only when false.
fn cmp_facts(
    op: CmpOp,
    (a, oa): (Term, i128),
    (c, oc): (Term, i128),
    truth: bool,
    out: &mut Vec<Rel>,
) {
    let (oa, oc) = (oa, oc);
    // `a < c`  ⟹  a − c ≤ (oc − oa) − 1 ;  `a ≤ c`  ⟹  a − c ≤ oc − oa.
    let lt_ac = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: a,
            lo: c,
            c: (oc - oa) - 1,
        })
    };
    let le_ac = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: a,
            lo: c,
            c: oc - oa,
        })
    };
    let lt_ca = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: c,
            lo: a,
            c: (oa - oc) - 1,
        })
    };
    let le_ca = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: c,
            lo: a,
            c: oa - oc,
        })
    };
    match (op, truth) {
        (CmpOp::Less, true) | (CmpOp::GreaterEq, false) => lt_ac(out), // a < c
        (CmpOp::Less, false) | (CmpOp::GreaterEq, true) => le_ca(out), // a >= c  (c <= a)
        (CmpOp::LessEq, true) | (CmpOp::Greater, false) => le_ac(out), // a <= c
        (CmpOp::LessEq, false) | (CmpOp::Greater, true) => lt_ca(out), // a > c   (c < a)
        (CmpOp::Eq, true) | (CmpOp::NotEq, false) => {
            le_ac(out);
            le_ca(out);
        }
        (CmpOp::Eq, false) | (CmpOp::NotEq, true) => {}
    }
}

/// Resolve a [`Rel`] over terms into a keyed `(DiffKey, MaxBound)` edge,
/// minting keys as needed. `None` when either term is past the key cap.
pub(super) fn to_edge(keys: &mut KeyMap, r: Rel) -> Option<(DiffKey, MaxBound)> {
    let hi = keys.intern(r.hi)?;
    let lo = keys.intern(r.lo)?;
    Some((DiffKey::new(hi, lo), MaxBound(r.c)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirCmpBinary, HirNodeId, HirType, LocalId};

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(k: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(k))
    }

    fn sub(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            op: axle_hir::ArithOp::Sub,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: axle_hir::ScalarSignedness::Signed,
        }))
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: axle_hir::ScalarSignedness::Signed,
        }))
    }

    #[test]
    fn test_decompose_lt_literal_bounds_against_zero() {
        // `i < 5` true ⟹ i − 0 ≤ 4 (against κ0).
        let c = cmp(CmpOp::Less, local(1), lit(5));
        let mut out = Vec::new();
        decompose(&c, true, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].hi, out[0].lo, out[0].c),
            (Term::Local(1), Term::Zero, 4)
        );
    }

    #[test]
    fn test_decompose_ge_literal_one_is_lower_bound_one() {
        // `i >= 1` true ⟹ 0 − i ≤ −1 (i.e. i ≥ 1), the a[i-1] lower witness.
        let c = cmp(CmpOp::GreaterEq, local(1), lit(1));
        let mut out = Vec::new();
        decompose(&c, true, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].hi, out[0].lo, out[0].c),
            (Term::Zero, Term::Local(1), -1)
        );
    }

    #[test]
    fn test_decompose_lt_term_minus_literal_folds_offset() {
        // `i < n - 1` true ⟹ i − n ≤ −2.
        let c = cmp(CmpOp::Less, local(1), sub(local(2), lit(1)));
        let mut out = Vec::new();
        decompose(&c, true, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].hi, out[0].lo, out[0].c),
            (Term::Local(1), Term::Local(2), -2)
        );
    }

    #[test]
    fn test_decompose_less_true_gives_strict_lt_edge() {
        // `i < n` true ⟹ i − n ≤ −1.
        let c = cmp(CmpOp::Less, local(1), local(2));
        let mut out = Vec::new();
        decompose(&c, true, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].hi, Term::Local(1));
        assert_eq!(out[0].lo, Term::Local(2));
        assert_eq!(out[0].c, -1);
    }

    #[test]
    fn test_decompose_ge_false_gives_strict_lt_edge() {
        // `size >= cap` false ⟹ size < cap ⟹ size − cap ≤ −1 (the staircase
        // fall-through edge).
        let c = cmp(CmpOp::GreaterEq, local(3), local(4));
        let mut out = Vec::new();
        decompose(&c, false, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].hi, Term::Local(3));
        assert_eq!(out[0].lo, Term::Local(4));
        assert_eq!(out[0].c, -1);
    }

    #[test]
    fn test_decompose_eq_false_yields_nothing() {
        // `!=`/`==` on the non-proving edge must add no relation.
        let c = cmp(CmpOp::Eq, local(1), local(2));
        let mut out = Vec::new();
        decompose(&c, false, &mut out);
        assert!(out.is_empty(), "== on the false edge proves no difference");
    }

    #[test]
    fn test_decompose_and_true_threads_both_sides() {
        // `i >= 0 && i < n` true ⟹ both edges.
        let left = cmp(CmpOp::GreaterEq, local(1), node(HirExprKind::IntLiteral(0)));
        let right = cmp(CmpOp::Less, local(1), local(2));
        let and = node(HirExprKind::LogicBinary(axle_hir::HirLogicBinary {
            op: axle_hir::LogicOp::And,
            lhs: Box::new(left),
            rhs: Box::new(right),
        }));
        let mut out = Vec::new();
        decompose(&and, true, &mut out);
        assert_eq!(out.len(), 2, "both conjuncts contribute a relation");
    }
}
