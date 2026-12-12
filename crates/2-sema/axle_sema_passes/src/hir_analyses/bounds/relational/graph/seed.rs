//! Assignment-derived difference seeds for the relational CFG builder.
//!
//! Given `target = rhs`, append the difference edges the assignment proves to a
//! node's assume set: an equality `target == t + off` (affine RHS), a modulo
//! upper bound `target < m` (`x % arr.length` / `x % k`), or a malloc-length
//! equality `length(target) == count`. Pure over the keymap + edge vector — the
//! CFG builder ([`super::cfg`]) owns the node / mode context and only calls this
//! in `Build`.

use axle_hir_core::ids::ParamId;
use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use axle_sema_kernel::relational::{DiffKey, MaxBound};

use super::extract::len_of_target;
use crate::hir_analyses::relational::domain::decompose::{len_term_of, operand_affine};
use crate::hir_analyses::relational::domain::terms::{KeyMap, Term};

/// Seed the difference facts `target = rhs` proves onto `assume`.
pub(crate) fn seed_assign(
    keys: &mut KeyMap,
    assume: &mut Vec<(DiffKey, MaxBound)>,
    target: Term,
    rhs: &HirExpr,
    recv: Option<ParamId>,
) {
    // Array alias: `oldData = self.data` binds one buffer to two names, so their
    // **lengths** are equal — a fact the value equality does not carry, since a
    // length is a separate term. The gate asks whether the value denotes a
    // buffer, not whether its type is spelled `T[]`.
    let denotes_buffer = rhs.ty.peel_array().is_some() || rhs.ty.peel_pointer().is_some();
    if denotes_buffer {
        if let (Some(lt), Some(lr)) = (len_of_target(target), len_term_of(rhs, recv)) {
            if lt != lr {
                if let (Some(a), Some(b)) = (keys.intern(lt), keys.intern(lr)) {
                    assume.push((DiffKey::new(a, b), MaxBound { limit: 0 }));
                    assume.push((DiffKey::new(b, a), MaxBound { limit: 0 }));
                }
            }
        }
    }
    if let Some((t, off)) = operand_affine(rhs, recv) {
        // A self-referential assignment (`x = x + c`, `x = x`) relates the NEW
        // value to the OLD, not an equality — the rebind's kill already handled
        // it. Seeding `x == x + c` would plant a contradictory self-edge
        // (`x − x ≤ −c`), a negative cycle that could poison a later query.
        if t == target {
            return;
        }
        if let (Some(a), Some(b)) = (keys.intern(target), keys.intern(t)) {
            // target == t + off  ⟺  target − t ≤ off  ∧  t − target ≤ −off.
            assume.push((DiffKey::new(a, b), MaxBound { limit: off }));
            assume.push((DiffKey::new(b, a), MaxBound { limit: -off }));
        }
        return;
    }
    // Modulo upper bound — sound for any dividend sign, since `|x % m| < m` for
    // `m > 0` (a `% 0` traps first); the `≥ 0` lower half rides `crate::hir_analyses::relational::dataflow::nonneg`.
    if let HirExprKind::ArithBinary(b) = &rhs.kind {
        if matches!(b.op, ArithOp::Mod) {
            match operand_affine(&b.rhs, recv) {
                // `x % arr.length` < arr.length.
                Some((m @ Term::Len(_), 0)) => {
                    if let (Some(a), Some(mk)) = (keys.intern(target), keys.intern(m)) {
                        assume.push((DiffKey::new(a, mk), MaxBound { limit: -1 }));
                    }
                }
                // `x % k` < k for a positive literal k: target ≤ k − 1.
                Some((Term::Zero, k)) if k > 0 => {
                    if let Some(a) = keys.intern(target) {
                        assume.push((DiffKey::new(a, 0), MaxBound { limit: k - 1 }));
                    }
                }
                // A variable / non-length modulus cannot be proven positive here.
                Some(_) | None => {}
            }
        }
    }
    // malloc-length: `target = new T[count]` ⟹ `length(target) == count` —
    // the equality the constructor's `self.keys = new K[cap]` needs so the
    // class invariant can be inferred. Positivity-free (the element count is
    // exactly `count`).
    if let HirExprKind::NewArray(m) = &rhs.kind {
        if let (Some((ct, coff)), Some(lt)) =
            (operand_affine(&m.count, recv), len_of_target(target))
        {
            if let (Some(a), Some(b)) = (keys.intern(lt), keys.intern(ct)) {
                assume.push((DiffKey::new(a, b), MaxBound { limit: coff })); // len − count ≤ coff
                assume.push((DiffKey::new(b, a), MaxBound { limit: -coff })); // count − len ≤ −coff
            }
        }
    }
}

/// The literal step a statement-position `x++`, `x--`, `x += k` or `x -= k`
/// applies to its target, as `(target, signed step)`.
///
/// The same fact `x = x + k` states, spelled with an operator: the new value is
/// the old one moved by a constant. Reading it lets the solver shift the
/// target's bounds by the step instead of killing them with the write, which is
/// what keeps a counter's relations (`count <= capacity`) alive across the
/// increment that does not break them.
///
/// The step is reported in unbounded integers; the target's width, which decides
/// whether the sum wraps, is read off the expression's type by the caller and
/// applied by the kernel's `shifted_wrapping_edges`.
pub(crate) fn literal_step(e: &HirExpr, recv: Option<ParamId>) -> Option<(&HirLValue, i128)> {
    match &e.kind {
        HirExprKind::IncDec(d) => {
            let step = match d.op {
                IncDecOp::PreInc | IncDecOp::PostInc => 1,
                IncDecOp::PreDec | IncDecOp::PostDec => -1,
            };
            Some((&d.target, step))
        }
        HirExprKind::Compound(c) => {
            let (Term::Zero, magnitude) = operand_affine(&c.value, recv)? else {
                return None;
            };
            let step = match c.op {
                CompoundOp::Arith(ArithOp::Add) => magnitude,
                CompoundOp::Arith(ArithOp::Sub) => magnitude.checked_neg()?,
                CompoundOp::Arith(ArithOp::Mul | ArithOp::Div | ArithOp::Mod)
                | CompoundOp::Bit(_) => {
                    return None;
                }
            };
            Some((&c.target, step))
        }
        _ => None,
    }
}
