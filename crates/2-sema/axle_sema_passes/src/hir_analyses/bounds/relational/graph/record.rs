//! The recorded index access + its construction from a plain `arr[i]` shape.
//!
//! A [`Rec`] is what the solver needs to try to prove one access in-bounds and,
//! if proven, to identify it for the stamp phase. [`build_rec`] extracts it from
//! the receiver / index HIR: it succeeds for a bare-binding array indexed by an
//! affine `base + off` over a bare binding, and — when that refuses — for a
//! **shifted** index `base + shift` carrying a second tracked term the consumer
//! cancels against a length that carries it too. Anything else stays `Checked`
//! (sound by omission).

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::verdict::{HirLenSource, HirPrecheckWindow};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirBoundsPrecheck;

use axle_sema_kernel::relational::{checked_access_edges, DiffKey, MaxBound};

use super::extract::{affine_index, shifted_index};
use crate::hir_analyses::relational::domain::decompose::len_term_of;
use crate::hir_analyses::relational::domain::terms::KeyMap;

/// Which halves of `0 <= index < length` a recorded access must prove to lose
/// its guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Halves {
    /// An element access: the guard traps on either side.
    Both,
    /// A restated loop guard: the first index it reaches is a non-negative
    /// literal and the walk ascends, so only the last one needs a proof.
    UpperOnly,
}

/// A recorded index access — the pieces the solver needs to try to prove it
/// in-bounds and, if proven, the sequence number that identifies it for the
/// stamp phase.
pub(crate) struct Rec {
    /// Sequence number: the `n`-th recorded access, a stamp-stable identity.
    pub(crate) seq: usize,
    /// The CFG node the access lives in — the point whose in-state holds.
    pub(crate) node: usize,
    /// The HIR node the access *is*, spelled as the receiver's — the same
    /// anchor `range` and `bounds_dom` file their verdicts at, so the three
    /// verdicts about one access agree on which access they are about.
    ///
    /// Distinct from `node` above, which is a position in this pass's own CFG
    /// and means nothing outside it. Filing that one under a HIR node's name is
    /// how a refusal came to be reported against whichever expression happened
    /// to hold the same number.
    pub(crate) hir_node: HirNodeId,
    /// Key of the index term (a bare binding).
    pub(crate) idx_key: u32,
    /// Key of the receiver's length term (`Len` / `FieldLen` / `PlaceFieldLen`).
    pub(crate) len_key: u32,
    /// Constant offset of the affine index `base + off` (`a[i + 2]` → `2`,
    /// `a[i - 1]` → `-1`, bare `a[i]` → `0`). The bounds become
    /// `base + off < len` (upper) and `base + off ≥ 0` (lower).
    pub(crate) off: i128,
    /// Key of a **variable** shift the index also carries (`meta[slot + cap]` →
    /// `cap`), when the index is `base + shift + off` rather than affine.
    ///
    /// `base + shift < len` is a three-variable constraint the domain cannot
    /// state, so an access carrying one is provable only by *cancelling* the
    /// shift against a length that carries it too
    /// (`meta.length ≥ cap + 16` ⟹ `slot + cap < meta.length` reduces to
    /// `slot < 16`). `None` for the ordinary affine shape.
    pub(crate) shift_key: Option<u32>,
    /// The halves of the obligation this record must prove.
    pub(crate) halves: Halves,
}

/// The pair of keys a guard that actually executed compared: the access has
/// fallen through, so `0 <= index < length` holds right after it.
#[derive(Clone, Copy)]
pub(crate) struct GuardedPair {
    /// Key of the index binding the guard read.
    pub(crate) index: u32,
    /// Key of the length term the guard compared it against.
    pub(crate) length: u32,
}

impl GuardedPair {
    /// Whether a write that killed `rewritten_keys` left both keys of the pair
    /// alone. The relation holds only while the guard's own two operands still
    /// hold the values it compared.
    fn survives(&self, rewritten_keys: &HashSet<u32>) -> bool {
        !rewritten_keys.contains(&self.index) && !rewritten_keys.contains(&self.length)
    }

    /// The edges this fall-through proves — `0 <= index` and `index < length` —
    /// or none, when a write killed one of the two keys they name.
    pub(crate) fn surviving_edges(
        &self,
        rewritten_keys: &HashSet<u32>,
    ) -> Vec<(DiffKey, MaxBound)> {
        if self.survives(rewritten_keys) {
            checked_access_edges(DiffKey::new(self.index, self.length))
        } else {
            Vec::new()
        }
    }
}

/// An access recorded while its node's payload is assembled, before the builder
/// has minted a node for it. It becomes a [`Rec`] when it does — which is how
/// the walk avoids ever choosing a node id.
pub(crate) struct PendingRec {
    /// Sequence number: the `n`-th recorded access.
    pub(crate) seq: usize,
    /// The receiver's HIR node — see [`Rec::hir_node`].
    hir_node: HirNodeId,
    idx_key: u32,
    len_key: u32,
    off: i128,
    shift_key: Option<u32>,
    halves: Halves,
    /// What falling through the access's own guard establishes, when that guard
    /// exists and compares exactly the tracked terms. `None` for an access whose
    /// receiver carries no length (no guard is emitted, nothing was compared) and
    /// for an index that is more than the bare binding: `base + off` can wrap in
    /// the index width, and the sum the guard saw is then not `base`'s value.
    established: Option<GuardedPair>,
}

impl PendingRec {
    /// The relation this access's guard leaves behind it, see [`GuardedPair`].
    pub(crate) fn established(&self) -> Option<GuardedPair> {
        self.established
    }

    /// The record, now that the builder has given its node an id.
    pub(crate) fn at(&self, node: usize) -> Rec {
        Rec {
            seq: self.seq,
            node,
            hir_node: self.hir_node,
            idx_key: self.idx_key,
            len_key: self.len_key,
            off: self.off,
            shift_key: self.shift_key,
            halves: self.halves,
        }
    }
}

/// Build an access record: the index must be an affine `base + off` over a bare
/// binding (or the shifted `base + shift + off` that [`shifted_index`] recovers),
/// the receiver a bare-binding array whose length term is trackable.
/// Both terms are interned into `keys`; `None` (untracked) when either is not a
/// plain shape or the key cap is hit.
///
/// `len_source` says whether the access's guard exists at all: an `Unknown`
/// source emits no trap, so falling through it proves nothing.
pub(crate) fn build_rec(
    keys: &mut KeyMap,
    receiver: &HirExpr,
    idx: &HirExpr,
    len_source: HirLenSource,
    seq: usize,
    recv: Option<ParamId>,
) -> Option<PendingRec> {
    // The ordinary affine shape first; a shifted index (`base + shift`) only
    // when that refuses, so nothing already recorded changes.
    let (idx_term, shift_term, off) = match affine_index(idx, recv) {
        Some((t, off)) => (t, None, off),
        None => {
            let (base, shift, off) = shifted_index(idx, recv)?;
            (base, Some(shift), off)
        }
    };

    let len_term = len_term_of(receiver, recv)?;
    let idx_key = keys.intern(idx_term)?;
    let len_key = keys.intern(len_term)?;
    let shift_key = match shift_term {
        // A shift that cannot be interned leaves the access unrecorded rather
        // than recorded as if it had none — dropping it would understate the
        // index and could elide a genuinely out-of-bounds access.
        Some(t) => Some(keys.intern(t)?),
        None => None,
    };

    let guarded = off == 0 && shift_key.is_none() && len_source != HirLenSource::Unknown;

    Some(PendingRec {
        seq,
        hir_node: receiver.id,
        idx_key,
        len_key,
        off,
        shift_key,
        halves: Halves::Both,
        established: guarded.then_some(GuardedPair {
            index: idx_key,
            length: len_key,
        }),
    })
}

/// Build the record of a loop's preheader bounds check — the guard
/// `auto_vectorize` restates for its vector main loop, or the one
/// `loop_bounds_hoist` hoists ahead of a counted loop of any of the three forms
/// — posed as the access at the last index the loop reaches.
///
/// The precheck must be one unit-step level over a literal start, with the
/// buffer's length read from a stamped source and the loop's end an affine term
/// of a bare binding; anything else is left unrecorded and keeps its guard.
/// The last index is `limit - 1 + (base - first)`, so the obligation is
/// `limit + offset - 1 < length`. The first index, `base`, is a literal and the
/// walk ascends, so a non-negative `base` is the whole lower half — a precheck
/// whose `base` is negative is left unrecorded and keeps its below-zero trap.
pub(crate) fn build_precheck_rec(
    keys: &mut KeyMap,
    precheck: &HirBoundsPrecheck,
    seq: usize,
    recv: Option<ParamId>,
) -> Option<PendingRec> {
    let [level] = precheck.levels.as_slice() else {
        return None;
    };

    let walks_one_element = level.step == 1
        && level.stride == 1
        && precheck.extent == 1
        && precheck.window == HirPrecheckWindow::default()
        && precheck.index_limit.is_none()
        && precheck.len_source != HirLenSource::Unknown;
    if !walks_one_element {
        return None;
    }

    let first = level.first.as_int_literal()?;
    let base = precheck.base.as_int_literal()?;
    if base < 0 {
        return None;
    }

    let (end_term, end_off) = affine_index(&level.limit, recv)?;
    let len_term = len_term_of(&precheck.receiver, recv)?;
    let off = end_off
        .checked_add(base.checked_sub(first)?)?
        .checked_sub(1)?;
    let idx_key = keys.intern(end_term)?;
    let len_key = keys.intern(len_term)?;

    Some(PendingRec {
        seq,
        hir_node: precheck.receiver.id,
        idx_key,
        len_key,
        off,
        shift_key: None,
        halves: Halves::UpperOnly,
        established: None,
    })
}
