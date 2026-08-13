//! Assignment-derived difference seeds for the relational CFG builder.
//!
//! Given `target = rhs`, append the difference edges the assignment proves to a
//! node's assume set: an equality `target == t + off` (affine RHS), a modulo
//! upper bound `target < m` (`x % arr.length` / `x % k`), or a malloc-length
//! equality `length(target) == count`. Pure over the keymap + edge vector — the
//! CFG builder ([`crate::hir_analyses::relational::cfg`]) owns the node / mode context and only calls this
//! in `Build`.

use axle_hir::{ArithOp, CmpOp, HirExpr, HirExprKind};
use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::decompose::{len_term_of, operand_affine};
use crate::hir_analyses::relational::extract::len_of_target;
use crate::hir_analyses::relational::terms::{KeyMap, Term};

/// Seed the difference facts `target = rhs` proves onto `assume`.
pub(super) fn seed_assign(
    keys: &mut KeyMap,
    assume: &mut Vec<(DiffKey, MaxBound)>,
    target: Term,
    rhs: &HirExpr,
) {
    // Array alias: `oldData = self.data` binds one buffer to two names, so their
    // **lengths** are equal — a fact the value equality does not carry, since a
    // length is a separate term. `__growTo` is the case it exists for: it saves
    // the old buffer, replaces `self.data`, then copies `oldData[i]` under
    // `i < self.len`. Once `self.data` is rebound its `FieldLen` is gone, and
    // without this there is nothing tying the surviving name to the capacity the
    // entry invariant bounded.
    //
    // Sound because the two names denote one buffer at the moment of the bind,
    // and each side's length is killed independently when *its* name is rebound —
    // `self.data = malloc(…)` drops `FieldLen(data)` and leaves `Len(oldData)`,
    // which is right: `oldData` still points at the old buffer.
    if matches!(rhs.ty, axle_hir::HirType::Array { .. }) {
        if let (Some(lt), Some(lr)) = (len_of_target(target), len_term_of(rhs)) {
            if lt != lr {
                if let (Some(a), Some(b)) = (keys.intern(lt), keys.intern(lr)) {
                    assume.push((DiffKey::new(a, b), MaxBound(0)));
                    assume.push((DiffKey::new(b, a), MaxBound(0)));
                }
            }
        }
    }
    if let Some((t, off)) = operand_affine(rhs) {
        // A self-referential assignment (`x = x + c`, `x = x`) relates the NEW
        // value to the OLD, not an equality — the rebind's kill already handled
        // it. Seeding `x == x + c` would plant a contradictory self-edge
        // (`x − x ≤ −c`), a negative cycle that could poison a later query.
        if t == target {
            return;
        }
        if let (Some(a), Some(b)) = (keys.intern(target), keys.intern(t)) {
            // target == t + off  ⟺  target − t ≤ off  ∧  t − target ≤ −off.
            let off = off as i128;
            assume.push((DiffKey::new(a, b), MaxBound(off)));
            assume.push((DiffKey::new(b, a), MaxBound(-off)));
        }
        return;
    }
    // Modulo upper bound — sound for any dividend sign, since `|x % m| < m` for
    // `m > 0` (a `% 0` traps first); the `≥ 0` lower half rides `crate::hir_analyses::relational::nonneg`.
    if let HirExprKind::ArithBinary(b) = &rhs.kind {
        if matches!(b.op, ArithOp::Mod) {
            match operand_affine(&b.rhs) {
                // `x % arr.length` < arr.length.
                Some((m @ Term::Len(_), 0)) => {
                    if let (Some(a), Some(mk)) = (keys.intern(target), keys.intern(m)) {
                        assume.push((DiffKey::new(a, mk), MaxBound(-1)));
                    }
                }
                // `x % k` < k for a positive literal k: target ≤ k − 1.
                Some((Term::Zero, k)) if k > 0 => {
                    if let Some(a) = keys.intern(target) {
                        assume.push((DiffKey::new(a, 0), MaxBound((k as i128) - 1)));
                    }
                }
                // A variable / non-length modulus cannot be proven positive here.
                Some(_) | None => {}
            }
        }
    }
    // Selection bound — `target = a < b ? a : b` is a minimum, and a minimum is
    // below **both** its operands at once. Two edges, both unconditionally true,
    // where the ordinary join of the two arms keeps neither: the join can only
    // say `target <= max(a, b)`, which no difference edge names.
    //
    // The guard is what makes it a minimum rather than an arbitrary selection,
    // so the comparison and the arms have to agree — `a < b ? a : b` is one,
    // `a < b ? b : a` is a maximum, and `c ? a : b` for an unrelated `c` is
    // neither. Recognised by that shape, never by a callee's name: a `min`
    // spelled as a helper call, a ternary or an `if` is the same fact, and only
    // the shape is a property of the program.
    if let Some((lo, hi, kind)) = selection_operands(rhs) {
        if let (Some(t), Some(a), Some(b)) = (
            keys.intern(target),
            operand_affine(&lo).and_then(|(t, o)| keys.intern(t).map(|k| (k, o as i128))),
            operand_affine(&hi).and_then(|(t, o)| keys.intern(t).map(|k| (k, o as i128))),
        ) {
            match kind {
                // min: target − a ≤ off_a and target − b ≤ off_b.
                Selection::Min => {
                    assume.push((DiffKey::new(t, a.0), MaxBound(a.1)));
                    assume.push((DiffKey::new(t, b.0), MaxBound(b.1)));
                }
                // max: the mirror — a − target ≤ −off_a and b − target ≤ −off_b.
                Selection::Max => {
                    assume.push((DiffKey::new(a.0, t), MaxBound(-a.1)));
                    assume.push((DiffKey::new(b.0, t), MaxBound(-b.1)));
                }
            }
        }
    }
    // malloc-length: `target = malloc<T>(count)` ⟹ `length(target) == count` —
    // the equality the constructor's `self.keys = malloc<K>(cap)` needs so the
    // class invariant can be inferred. Positivity-free (the element count is
    // exactly `count`).
    if let HirExprKind::MallocArray(m) = &rhs.kind {
        if let (Some((ct, coff)), Some(lt)) = (operand_affine(&m.count), len_of_target(target)) {
            if let (Some(a), Some(b)) = (keys.intern(lt), keys.intern(ct)) {
                let coff = coff as i128;
                assume.push((DiffKey::new(a, b), MaxBound(coff))); // len − count ≤ coff
                assume.push((DiffKey::new(b, a), MaxBound(-coff))); // count − len ≤ −coff
            }
        }
    }
}

/// The two operand terms of a recognised **minimum**, for the state-conditional
/// half of the rule.
///
/// The upper edges (`target <= a`, `target <= b`) are unconditional and belong
/// here, in the seeder. The lower one does not: a minimum is `>= 0` exactly when
/// *both* its operands are, which only the solved state at that point can say —
/// so it lives with the other conditional steps, in
/// [`consume::close_selections`](crate::hir_analyses::relational::consume::close_selections).
/// A maximum needs no such step: `target >= a` is already one of its own edges,
/// so a non-negative operand carries the floor transitively.
pub(super) fn selection_min_terms(rhs: &HirExpr) -> Option<(Term, Term)> {
    let (lo, hi, kind) = selection_operands(rhs)?;
    if kind != Selection::Min {
        return None;
    }
    // Only a bare pair contributes: an offset would make the floor `>= off`
    // rather than `>= 0`, which is a different (and unneeded) fact.
    match (operand_affine(&lo)?, operand_affine(&hi)?) {
        ((a, 0), (b, 0)) => Some((a, b)),
        _ => None,
    }
}

/// Which extremum a recognised selection computes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    /// Below both operands.
    Min,
    /// Above both operands.
    Max,
}

/// A ternary that selects an extremum of its own two comparison operands,
/// returned as `(first_operand, second_operand, which)`.
///
/// The shape has to close on itself to be an extremum: the comparison's two
/// sides and the two arms must be the *same pair*, taken in the orientation the
/// operator names. `a < b ? a : b` is a minimum; swap the arms and it is a
/// maximum; compare one pair and select from another and it is neither, which is
/// why the arms are matched against the operands rather than merely counted.
///
/// Equality-inclusive operators (`<=`, `>=`) select the same value as their
/// strict forms whenever the two differ, and either operand when they are equal
/// — an extremum in both cases, so both are accepted.
fn selection_operands(e: &HirExpr) -> Option<(HirExpr, HirExpr, Selection)> {
    let HirExprKind::Ternary(c) = &e.kind else {
        return None;
    };
    let HirExprKind::CmpBinary(cmp) = &c.cond.kind else {
        return None;
    };
    // `lhs OP rhs ? then : else`, with `{then, else}` the same pair as
    // `{lhs, rhs}`. Which extremum follows from the operator and from which
    // side the `then` arm took.
    let then_is_lhs = same_operand(&c.then_expr, &cmp.lhs) && same_operand(&c.else_expr, &cmp.rhs);
    let then_is_rhs = same_operand(&c.then_expr, &cmp.rhs) && same_operand(&c.else_expr, &cmp.lhs);
    let picks_lesser = match cmp.op {
        CmpOp::Less | CmpOp::LessEq => then_is_lhs,
        CmpOp::Greater | CmpOp::GreaterEq => then_is_rhs,
        _ => return None,
    };
    let picks_greater = match cmp.op {
        CmpOp::Less | CmpOp::LessEq => then_is_rhs,
        CmpOp::Greater | CmpOp::GreaterEq => then_is_lhs,
        _ => return None,
    };
    let kind = if picks_lesser {
        Selection::Min
    } else if picks_greater {
        Selection::Max
    } else {
        return None;
    };
    Some((
        c.then_expr.as_ref().clone(),
        c.else_expr.as_ref().clone(),
        kind,
    ))
}

/// Whether two operand expressions name the same tracked term with the same
/// offset — the identity check the selection shape closes on.
fn same_operand(a: &HirExpr, b: &HirExpr) -> bool {
    match (operand_affine(a), operand_affine(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}
