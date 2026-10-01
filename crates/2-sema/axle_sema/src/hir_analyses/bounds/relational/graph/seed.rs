//! Assignment-derived difference seeds for the relational CFG builder.
//!
//! Given `target = rhs`, append the difference edges the assignment proves to a
//! node's assume set: an equality `target == t + off` (affine RHS), a modulo
//! upper bound `target < m` (`x % arr.length` / `x % k`), or a malloc-length
//! equality `length(target) == count`. Pure over the keymap + edge vector — the
//! CFG builder ([`crate::hir_analyses::relational::cfg`]) owns the node / mode context and only calls this
//! in `Build`.

use axle_hir::{ArithOp, HirExpr, HirExprKind};

use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::decompose::{len_term_of, operand_affine};
use crate::hir_analyses::relational::extract::len_of_target;
use crate::hir_analyses::relational::terms::{KeyMap, Term};

/// Seed the difference facts `target = rhs` proves onto `assume`.
pub(crate) fn seed_assign(
    keys: &mut KeyMap,
    assume: &mut Vec<(DiffKey, MaxBound)>,
    target: Term,
    rhs: &HirExpr,
) {
    // Array alias: `oldData = self.data` binds one buffer to two names, so their
    // **lengths** are equal — a fact the value equality does not carry, since a
    // length is a separate term. The gate asks whether the value denotes a
    // buffer, not whether its type is spelled `T[]`.
    let denotes_buffer = rhs.ty.peel_array().is_some() || rhs.ty.peel_pointer().is_some();
    if denotes_buffer {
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
                        assume.push((DiffKey::new(a, 0), MaxBound(k - 1)));
                    }
                }
                // A variable / non-length modulus cannot be proven positive here.
                Some(_) | None => {}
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
                assume.push((DiffKey::new(a, b), MaxBound(coff))); // len − count ≤ coff
                assume.push((DiffKey::new(b, a), MaxBound(-coff))); // count − len ≤ −coff
            }
        }
    }
}
