//! Compile-time bounds inference for array index access.
//!
//! `IntRange` tracks `[lo, hi[` (exclusive on `hi`) per local. Either
//! bound may be `None` — read as "unknown lower / upper". A range
//! that has both ends and lies within `[0, len[` proves an
//! `arr[idx]` is in-bounds.
//!
//! `BoundsScope` is a stack of frames, like `ScopeEnv` for
//! identifiers — pushed on `if` / `for-of` entry, popped on exit.
//! Constraints from a condition only apply inside the corresponding
//! frame.
//!
//! The two pieces are consumed by:
//! - [`crate::hir_builder::expr::collections::index_access`] for the
//!   actual `arr[idx]` proof.
//! - [`crate::hir_builder::stmt::loops`] to pin a `for-of` induction
//!   variable's range.
//! - [`crate::hir_builder::stmt::if_stmt`] to push then-branch
//!   constraints.
//! - [`crate::hir_builder::stmt::var_decl`] to bind constant locals.

pub mod infer;
pub mod propagate;

use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, LocalId};
use std::collections::HashMap;

/// Run the index-access bounds check against a statically-sized
/// receiver. Shared by `expr::collections::index_access` (rvalue
/// reads) and `expr::lvalue::convert` (writes through `arr[i] = …`)
/// so both surfaces enforce the same compile-time guarantees.
///
/// Emits hard errors only for *provably* bad accesses (literal
/// out-of-range, for-of range overflow, provably-negative index).
/// Unprovable indices are accepted silently — a strict-mode bounds
/// check would reject realistic loops that mutate the index, so the
/// "needs an `if` guard" diagnostic is deferred (slot E0295 retired).
pub(crate) fn check_index_access(
    receiver_ty: &HirType,
    idx: &HirExpr,
    scope: &BoundsScope,
    errors: &mut Vec<SemanticError>,
    span: Span,
) {
    // Receiver-shape gating: only `Array<T, ?>` participates. Static
    // sizes get the full upper-bound check; dynamic sizes still get
    // the negative-index check (`arr[-1]` is wrong regardless of the
    // runtime length). Non-array receivers fall through to the
    // codegen index lowering with no compile-time guarantee.
    let static_len = match receiver_ty {
        HirType::Array {
            size: axle_hir::ArraySize::Static(n),
            ..
        } => Some(*n),
        HirType::Array {
            size: axle_hir::ArraySize::Dynamic,
            ..
        } => None,
        _ => return,
    };
    let r = infer::infer_range(idx, scope);
    match (r.lo, r.hi, static_len) {
        (Some(lo), _, _) if lo < 0 => errors.push(SemanticError::index_negative(span)),
        (Some(lo), Some(hi), Some(n)) if hi > n as i64 || lo >= n as i64 => {
            errors.push(SemanticError::index_out_of_bounds(lo, hi, n, span))
        }
        _ => {}
    }
}

/// Statically-known integer range `[lo, hi[`. Exclusive on `hi` to
/// match the `0..n` for-of convention.
///
/// `None` on either side means "unknown" — a one-sided range still
/// helps narrow some checks but cannot prove `is_valid_index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IntRange {
    pub lo: Option<i64>,
    pub hi: Option<i64>,
}

impl IntRange {
    pub(crate) fn exact(v: i64) -> Self {
        Self {
            lo: Some(v),
            hi: Some(v + 1),
        }
    }

    pub(crate) fn from_range(lo: i64, hi: i64) -> Self {
        Self {
            lo: Some(lo),
            hi: Some(hi),
        }
    }

    pub(crate) fn unknown() -> Self {
        Self { lo: None, hi: None }
    }

    /// `true` iff the range is fully contained in `[0, len[` —
    /// proving an index access is safe at compile time.
    #[allow(dead_code)] // exercised by the unit tests below; production caller (bce) lands later
    pub(crate) fn is_valid_index(&self, len: u64) -> bool {
        match (self.lo, self.hi) {
            (Some(lo), Some(hi)) => lo >= 0 && hi <= len as i64,
            _ => false,
        }
    }
}

/// Per-binding range table, stacked like a scope env so `if` /
/// `for-of` frames can propagate constraints without leaking them
/// to siblings.
#[derive(Debug, Default)]
pub(crate) struct BoundsScope {
    frames: Vec<HashMap<u32, IntRange>>,
}

impl BoundsScope {
    pub(crate) fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    pub(crate) fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    pub(crate) fn pop(&mut self) {
        // Keep the root frame so a stray pop doesn't desync the stack.
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Number of frames currently on the stack. For tests that need
    /// to assert push / pop symmetry on lowering helpers.
    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Record a range for `id` in the top frame. Overwrites any
    /// shadowed range from a parent frame within this scope.
    pub(crate) fn bind_local(&mut self, id: LocalId, range: IntRange) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(id.0, range);
        }
    }

    /// Tighten the upper bound of `id` (used when `propagate` sees
    /// `i < N`). Searches frames from innermost to outermost; on
    /// miss, seeds a fresh entry in the top frame.
    pub(crate) fn constrain_hi(&mut self, id: LocalId, hi: i64) {
        for frame in self.frames.iter_mut().rev() {
            if let Some(r) = frame.get_mut(&id.0) {
                r.hi = Some(r.hi.map(|e| e.min(hi)).unwrap_or(hi));
                return;
            }
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(
                id.0,
                IntRange {
                    lo: None,
                    hi: Some(hi),
                },
            );
        }
    }

    /// Symmetric to `constrain_hi` for `i >= N` / `i > N`.
    pub(crate) fn constrain_lo(&mut self, id: LocalId, lo: i64) {
        for frame in self.frames.iter_mut().rev() {
            if let Some(r) = frame.get_mut(&id.0) {
                r.lo = Some(r.lo.map(|e| e.max(lo)).unwrap_or(lo));
                return;
            }
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(
                id.0,
                IntRange {
                    lo: Some(lo),
                    hi: None,
                },
            );
        }
    }

    /// Look up `id` from innermost frame outward. `None` if no
    /// frame ever bound or constrained it.
    pub(crate) fn range_of(&self, id: LocalId) -> Option<IntRange> {
        for frame in self.frames.iter().rev() {
            if let Some(r) = frame.get(&id.0) {
                return Some(r.clone());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_makes_singleton_range() {
        let r = IntRange::exact(7);
        assert_eq!(r.lo, Some(7));
        assert_eq!(r.hi, Some(8));
        assert!(r.is_valid_index(10));
        assert!(!r.is_valid_index(7));
    }

    #[test]
    fn unknown_never_proves() {
        assert!(!IntRange::unknown().is_valid_index(1000));
    }

    #[test]
    fn negative_lower_bound_is_invalid() {
        assert!(!IntRange::from_range(-1, 5).is_valid_index(10));
    }

    #[test]
    fn scope_constrain_tightens_existing() {
        let mut s = BoundsScope::new();
        let id = LocalId::new(0);
        s.bind_local(id, IntRange::from_range(0, 100));
        s.constrain_hi(id, 10);
        let r = s.range_of(id).unwrap();
        assert_eq!(r.hi, Some(10));
        assert_eq!(r.lo, Some(0));
    }

    #[test]
    fn scope_pop_drops_frame_constraints() {
        let mut s = BoundsScope::new();
        let id = LocalId::new(0);
        s.push();
        s.bind_local(id, IntRange::exact(3));
        s.pop();
        assert!(s.range_of(id).is_none());
    }
}
