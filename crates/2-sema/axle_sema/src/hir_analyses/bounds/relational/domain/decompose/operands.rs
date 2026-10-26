//! Operand recognition — the HIR shapes the difference domain can name as a
//! term, as an affine `term + offset`, or as a quotient / product / selection
//! it can bound. Each answers `None` (or nothing) for a shape it cannot soundly
//! name, so an unrecognised operand drops a fact rather than inventing one.
//!
//! Every `_ =>` arm here is a shape recogniser answering "not this form"; none
//! dispatches over all expression kinds, so none can hide a new one.

use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirExprKind, ParamId};

use crate::hir_analyses::relational::domain::terms::{Place, Term};

/// Map a comparison / assignment operand to an affine `term + off` — the shape
/// the relational domain reasons over. A bare binding or `place.length` is
/// `(term, 0)`; an integer literal `k` is `(Zero, k)` (so `i < 5` and `i >= 1`
/// become difference bounds against κ0); `term ± k` carries the constant into
/// the offset (`n - 1`, `a.length - 1`). Anything else (a call, a field, `k*i`)
/// is untracked (`None`).
pub(crate) fn operand_affine(e: &HirExpr, recv: Option<ParamId>) -> Option<(Term, i128)> {
    if let Some(t) = bare_term(e, recv) {
        return Some((t, 0));
    }
    match &peel_widening_int_cast(e).kind {
        HirExprKind::IntLiteral(k) => Some((Term::Zero, *k)),
        HirExprKind::ArithBinary(b) => match b.op {
            ArithOp::Add => {
                if let (Some(t), Some(k)) = (bare_term(&b.lhs, recv), int_lit(&b.rhs)) {
                    return Some((t, k));
                }
                if let (Some(k), Some(t)) = (int_lit(&b.lhs), bare_term(&b.rhs, recv)) {
                    return Some((t, k));
                }
                None
            }
            // `term - k`; a `- i64::MIN` offset overflows on negation, dropped.
            ArithOp::Sub => {
                let (Some(t), Some(k)) = (bare_term(&b.lhs, recv), int_lit(&b.rhs)) else {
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
/// ([`crate::hir_analyses::relational::invariant::consume::close_quotients`]) holds only
/// for a non-negative dividend — truncation toward zero makes `q/k >= q` when
/// `q < 0` — so the consumer gates it on a proven `base + off >= 0`. That gate
/// is also what makes the two shift flavours interchangeable here: `ashr` and
/// `lshr` compute the same value on a non-negative operand, and a negative one
/// never reaches the tighten. The sift-parent index `parent = (i - 1) / 2`
/// (`< i`, `>= 0` under `i >= 1`) is the motivating shape.
///
/// A non-positive or non-literal divisor, and a negative shift count (UB in
/// LLVM), are not quotients here.
pub(crate) fn quotient_operand(e: &HirExpr, recv: Option<ParamId>) -> Option<(Term, i128)> {
    match &e.kind {
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Div) => {
            // A positive divisor (`k >= 1`): `q / k` lies in `[0, q]` for
            // `q >= 0`. A divisor `<= 0` (or non-literal) flips or breaks the
            // bound — rejected.
            if int_lit(&b.rhs)? < 1 {
                return None;
            }
            operand_affine(&b.lhs, recv)
        }
        // A right shift by a literal is the same quotient written differently: for a
        // non-negative dividend `q >> k` **is** `q / 2^k`, in `[0, q]` under exactly
        // the premise `close_quotients` checks. Recognising only `/` would make the
        // bound depend on spelling, not a property of the program.
        //
        // Both shift flavours qualify for the same reason: the premise gates them to a
        // non-negative dividend, where `ashr` and `lshr` agree. A negative shift count
        // is UB in LLVM, so it is refused rather than reasoned about.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shr | BitOp::Ushr) => {
            if int_lit(&b.rhs)? < 0 {
                return None;
            }
            operand_affine(&b.lhs, recv)
        }
        _ => None,
    }
}

/// Which extremum a selection computes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Selection {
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
pub(crate) fn selection_operands(
    e: &HirExpr,
    recv: Option<ParamId>,
) -> Option<(&HirExpr, &HirExpr, Selection)> {
    let HirExprKind::Ternary(c) = &e.kind else {
        return None;
    };
    let HirExprKind::CmpBinary(cmp) = &c.cond.kind else {
        return None;
    };
    let then_is_lhs =
        same_operand(&c.then_expr, &cmp.lhs, recv) && same_operand(&c.else_expr, &cmp.rhs, recv);
    let then_is_rhs =
        same_operand(&c.then_expr, &cmp.rhs, recv) && same_operand(&c.else_expr, &cmp.lhs, recv);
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
fn same_operand(a: &HirExpr, b: &HirExpr, recv: Option<ParamId>) -> bool {
    match (operand_affine(a, recv), operand_affine(b, recv)) {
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
/// The bound this feeds ([`crate::hir_analyses::relational::invariant::consume::close_products`])
/// is `target >= base + c >= 0`, sound only for a non-negative, non-overflowing
/// base — both gates are the consumer's, since only the solved state can
/// discharge them. A negative `k` or `c` would invert the relation and is
/// refused here; a shift wide enough to overflow `i64` is refused for the same
/// reason.
pub(crate) fn product_operand(e: &HirExpr, recv: Option<ParamId>) -> Option<(Term, i128, i128)> {
    // `X + c` / `c + X`, where `X` is the scaled part. A bare scale is `c = 0`.
    if let HirExprKind::ArithBinary(b) = &peel_widening_int_cast(e).kind {
        if matches!(b.op, ArithOp::Add) {
            if let (Some((t, k)), Some(c)) = (scaled_term(&b.lhs, recv), int_lit(&b.rhs)) {
                return (c >= 0).then_some((t, k, c));
            }
            if let (Some(c), Some((t, k))) = (int_lit(&b.lhs), scaled_term(&b.rhs, recv)) {
                return (c >= 0).then_some((t, k, c));
            }
            return None;
        }
    }
    scaled_term(e, recv).map(|(t, k)| (t, k, 0))
}

/// `base * k` / `k * base` / `base << s`, as `(base, k)` with `k >= 1`.
fn scaled_term(e: &HirExpr, recv: Option<ParamId>) -> Option<(Term, i128)> {
    match &peel_widening_int_cast(e).kind {
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            if let (Some(t), Some(k)) = (bare_term(&b.lhs, recv), int_lit(&b.rhs)) {
                return (k >= 1).then_some((t, k));
            }
            let (Some(k), Some(t)) = (int_lit(&b.lhs), bare_term(&b.rhs, recv)) else {
                return None;
            };
            (k >= 1).then_some((t, k))
        }
        // `base << s` is `base * 2^s`. A shift at or past the i64 width has no
        // multiplier this domain can name (and is UB-adjacent), so it is refused
        // rather than saturated.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            let (t, s) = (bare_term(&b.lhs, recv)?, int_lit(&b.rhs)?);
            (0..SHIFT_LIMIT).contains(&s).then(|| (t, 1i128 << s))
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
pub(crate) fn peel_widening_int_cast(e: &HirExpr) -> &HirExpr {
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

fn bare_term(e: &HirExpr, recv: Option<ParamId>) -> Option<Term> {
    match &peel_widening_int_cast(e).kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        HirExprKind::Field(f) if is_self(&f.receiver, recv) => Some(Term::Field(f.index)),
        // A field of an arbitrary bare place (`arr.count`) — the place-rooted term.
        HirExprKind::Field(f) => place_of(&f.receiver).map(|p| Term::PlaceField(p, f.index)),
        HirExprKind::ArrayLen(l) => len_term_of(&l.receiver, recv),
        _ => None,
    }
}

/// `true` when `e` is the receiver of the function being analysed — a
/// `SelfExpr`, or the parameter `HirFunction::receiver_param` names.
///
/// The receiver is read, never presumed by position: `Param(0)` is a receiver
/// only in a function that *has* one, and a `static fn` (whose `Param(0)` is its
/// first ordinary argument) or a free function has none, so neither parameter is
/// `self`. Reading the position instead let a static method's first argument be
/// treated as the enclosing class's own instance — the class-invariant machinery
/// then handed it `self`'s bounds. `receiver` is the enclosing function's
/// `receiver_param`.
pub(crate) fn is_self(e: &HirExpr, receiver: Option<ParamId>) -> bool {
    match &e.kind {
        HirExprKind::SelfExpr => receiver.is_some(),
        HirExprKind::Param(id) => receiver == Some(*id),
        _ => false,
    }
}

/// The field index of a `self.<field>` read, or `None` when `e` does not read a
/// field through `recv` (the receiver `is_self` accepts).
pub(crate) fn self_field(e: &HirExpr, recv: Option<ParamId>) -> Option<u32> {
    match &e.kind {
        HirExprKind::Field(fa) if is_self(&fa.receiver, recv) => Some(fa.index),
        _ => None,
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
/// (`m == self.mask`, seeded by [`seed`](crate::hir_analyses::relational::graph::seed)) is what carries `m ≥ 0`
/// from the class invariant, and the same edge is what a rebind of `self.mask` kills — so
/// an alias that goes stale severs the chain instead of outliving it.
pub(crate) fn mask_operands(e: &HirExpr, recv: Option<ParamId>) -> Vec<Term> {
    let HirExprKind::BitBinary(b) = &e.kind else {
        return Vec::new();
    };
    if !matches!(b.op, BitOp::And) {
        return Vec::new();
    }
    [bare_term(&b.lhs, recv), bare_term(&b.rhs, recv)]
        .into_iter()
        .flatten()
        .collect()
}

/// The length term of an array expression: `Len(Place)` for a bare
/// local/param buffer, `FieldLen(idx)` for a self-rooted buffer field
/// (`self.keys.length`). `None` for any other receiver shape.
pub(crate) fn len_term_of(e: &HirExpr, recv: Option<ParamId>) -> Option<Term> {
    match &e.kind {
        HirExprKind::Field(f) if is_self(&f.receiver, recv) => Some(Term::FieldLen(f.index)),
        // A buffer field of an arbitrary bare place (`arr.data`) — its length is
        // the place-rooted `PlaceFieldLen`, so `arr.data[i]` becomes trackable.
        HirExprKind::Field(f) => place_of(&f.receiver).map(|p| Term::PlaceFieldLen(p, f.index)),
        _ => place_of(e).map(Term::Len),
    }
}

/// The first shift amount with no nameable multiplier: `1 << 63` is out of the
/// `i64` range the domain reasons in.
const SHIFT_LIMIT: i128 = 63;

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
pub(crate) fn operand_term(e: &HirExpr, recv: Option<ParamId>) -> Option<Term> {
    match operand_affine(e, recv) {
        Some((t, 0)) => Some(t),
        _ => None,
    }
}

/// The bare binding an array-length receiver names, or `None` for a field /
/// call / index receiver (whose length key would not be coarse-stable).
pub(crate) fn place_of(e: &HirExpr) -> Option<Place> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Place::Local(id.0)),
        HirExprKind::Param(id) => Some(Place::Param(id.0)),
        _ => None,
    }
}

/// The `Local`/`Param` a term names, if any — used to test whether a
/// comparison operand is a bare binding an index can be.
pub(crate) fn term_binding(t: Term) -> Option<Term> {
    matches!(t, Term::Local(_) | Term::Param(_)).then_some(t)
}
