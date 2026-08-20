//! The recorded index access + its construction from a plain `arr[i]` shape.
//!
//! A [`Rec`] is what the solver needs to try to prove one access in-bounds and,
//! if proven, to identify it for the stamp phase. [`build_rec`] extracts it from
//! the receiver / index HIR: it succeeds only for a bare-binding array indexed
//! by an affine `base + off` over a bare binding — the sole shape the difference
//! domain tracks; anything richer stays `Checked` (sound by omission).

use axle_hir::{HirExpr, HirNodeId};

use crate::hir_analyses::relational::decompose::len_term_of;
use crate::hir_analyses::relational::extract::{affine_index, shifted_index};
use crate::hir_analyses::relational::terms::KeyMap;

/// A recorded index access — the pieces the solver needs to try to prove it
/// in-bounds and, if proven, the sequence number that identifies it for the
/// stamp phase.
pub(super) struct Rec {
    /// Sequence number: the `n`-th recorded access, a stamp-stable identity.
    pub(super) seq: usize,
    /// The CFG node the access lives in — the point whose in-state holds.
    pub(super) node: usize,
    /// The HIR node the access *is*, spelled as the receiver's — the same
    /// anchor `range` and `bounds_dom` file their verdicts at, so the three
    /// verdicts about one access agree on which access they are about.
    ///
    /// Distinct from `node` above, which is a position in this pass's own CFG
    /// and means nothing outside it. Filing that one under a HIR node's name is
    /// how a refusal came to be reported against whichever expression happened
    /// to hold the same number.
    pub(super) hir_node: HirNodeId,
    /// Key of the index term (a bare binding).
    pub(super) idx_key: u32,
    /// Key of the receiver's length term (`Len(place)`).
    pub(super) len_key: u32,
    /// Constant offset of the affine index `base + off` (`a[i + 2]` → `2`,
    /// `a[i - 1]` → `-1`, bare `a[i]` → `0`). The bounds become
    /// `base + off < len` (upper) and `base + off ≥ 0` (lower).
    pub(super) off: i128,
    /// Key of a **variable** shift the index also carries (`meta[slot + cap]` →
    /// `cap`), when the index is `base + shift + off` rather than affine.
    ///
    /// `base + shift < len` is a three-variable constraint the domain cannot
    /// state, so an access carrying one is provable only by *cancelling* the
    /// shift against a length that carries it too
    /// (`meta.length ≥ cap + 16` ⟹ `slot + cap < meta.length` reduces to
    /// `slot < 16`). `None` for the ordinary affine shape.
    pub(super) shift_key: Option<u32>,
}

/// An access recorded while its node's payload is assembled, before the builder
/// has minted a node for it. It becomes a [`Rec`] when it does — which is how
/// the walk avoids ever choosing a node id.
pub(super) struct PendingRec {
    /// Sequence number: the `n`-th recorded access.
    pub(super) seq: usize,
    /// The receiver's HIR node — see [`Rec::hir_node`].
    hir_node: HirNodeId,
    idx_key: u32,
    len_key: u32,
    off: i128,
    shift_key: Option<u32>,
}

impl PendingRec {
    /// The record, now that the builder has given its node an id.
    pub(super) fn at(&self, node: usize) -> Rec {
        Rec {
            seq: self.seq,
            node,
            hir_node: self.hir_node,
            idx_key: self.idx_key,
            len_key: self.len_key,
            off: self.off,
            shift_key: self.shift_key,
        }
    }
}

/// Build an access record: the index must be an affine `base + off` over a bare
/// binding, the receiver a bare-binding array whose `Len` term is trackable.
/// Both terms are interned into `keys`; `None` (untracked) when either is not a
/// plain shape or the key cap is hit.
pub(super) fn build_rec(
    keys: &mut KeyMap,
    receiver: &HirExpr,
    idx: &HirExpr,
    seq: usize,
) -> Option<PendingRec> {
    // The ordinary affine shape first; a shifted index (`base + shift`) only
    // when that refuses, so nothing already recorded changes.
    let (idx_term, shift_term, off) = match affine_index(idx) {
        Some((t, off)) => (t, None, off),
        None => {
            let (base, shift, off) = shifted_index(idx)?;
            (base, Some(shift), off)
        }
    };
    let len_term = len_term_of(receiver)?;
    let idx_key = keys.intern(idx_term)?;
    let len_key = keys.intern(len_term)?;
    let shift_key = match shift_term {
        // A shift that cannot be interned leaves the access unrecorded rather
        // than recorded as if it had none — dropping it would understate the
        // index and could elide a genuinely out-of-bounds access.
        Some(t) => Some(keys.intern(t)?),
        None => None,
    };
    Some(PendingRec {
        seq,
        hir_node: receiver.id,
        idx_key,
        len_key,
        off,
        shift_key,
    })
}
