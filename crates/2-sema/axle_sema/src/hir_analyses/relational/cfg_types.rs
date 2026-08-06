//! The per-node data model of the relational constraint-CFG.
//!
//! Split from [`crate::hir_analyses::relational::cfg`] (the structured-HIR walker that *builds* the
//! graph) so the builder logic and the data it produces stay in focused
//! files: this module is pure data — the [`Payload`] each CFG node carries
//! into the solver's transfer function — with no walk logic of its own.

use axle_hir::HirNodeId;
use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::grow::GrowRec;
use crate::hir_analyses::relational::terms::Term;

/// What one argument of a resolved call contributes to the entry-fact query and
/// to the get/set fault discharge.
///
/// Each field is independently `None` when the argument is not a trackable
/// binding / place, or the key cap was hit — a missing field only ever costs a
/// proof, never soundness.
#[derive(Clone, Copy, Default)]
pub(super) struct ArgKeys {
    /// The argument's own difference key, as an index / size operand — a bare
    /// binding, or the binding under a peeled value-preserving cast.
    pub(super) own: Option<u32>,
    /// The key of `ContainerSize(arg)` when the argument is a bare place.
    pub(super) container_size: Option<u32>,
}

/// A resolved call site recorded during the CFG build — the bridge the
/// interprocedural size entry-fact ([`crate::hir_analyses::relational::interproc_fault`]) queries: at this
/// CFG node, for a candidate `(recv_pos, size_pos)` argument pair, does the
/// converged dataflow prove `arg[size_pos] <= ContainerSize(arg[recv_pos])`? The
/// per-arg keys are interned into the function's [`crate::hir_analyses::relational::terms::KeyMap`] at
/// build time so the query rides the same key space as the solved facts.
pub(super) struct CallSiteRec {
    /// The CFG node the call sits in — its in-state carries the proof.
    pub(super) node: usize,
    /// The call expression's HIR id — the stable key the syntactic and dataflow
    /// proof sources align on (a caller the CFG bails on still has a syntactic
    /// call site under the same id).
    pub(super) hir_node: HirNodeId,
    /// The resolved callee — what makes that function's *summary* instantiable
    /// here, as opposed to merely knowing a call happened.
    pub(super) callee: axle_hir::FunctionId,
    /// Per argument position, its [`ArgKeys`].
    pub(super) args: Vec<ArgKeys>,
}

/// The per-node relational payload consumed by the solver's transfer function.
#[derive(Default)]
pub(super) struct Payload {
    /// Difference edges this node assumes (a branch guard). Added to the state.
    pub(super) assume: Vec<(DiffKey, MaxBound)>,
    /// Bindings written here — every relation naming one is invalidated.
    pub(super) writes: Vec<Term>,
    /// Keys **rebound** here to a distinct value (`i = parent`, not a
    /// self-shift): the solver *eliminates* (projects out) each one before the
    /// write's kill, so a bound held only transitively through the old value
    /// (`parent ≤ i ≤ len`) is materialised as a direct edge (`parent ≤ len`)
    /// that survives the kill. A subset of [`Self::writes`]; a self-shift
    /// (`i = i - 1`) is handled by [`Self::shifts`] instead and is never here.
    pub(super) projects: Vec<u32>,
    /// `(index_key, mask_field_key)` pairs from `idx = X & self.<field>`: the
    /// solver bounds `idx` into `[0, field]` at this node **iff** it can prove
    /// the field non-negative there (Stage 2 masked-index elision).
    pub(super) masks: Vec<(u32, u32)>,
    /// Grow-call candidates (`self.__m(self.F * k)`) — the capacity-doubling
    /// transfer, validated against the grow-helper set in the solver.
    pub(super) grows: Vec<GrowRec>,
    /// `(field_key, offset)` self-referential field increments (`self.len =
    /// self.len + c`): the solver **shifts** the field's bounds by `c` instead
    /// of killing them, so `len < cap` becomes `len + 1 <= cap`.
    pub(super) shifts: Vec<(u32, i128)>,
    /// The size-effect a call at this node has on a container's `ContainerSize`
    /// term (`(container_size_key, effect)`). A call is a **barrier for every**
    /// `ContainerSize` term (a container may be mutated through an alias), so the
    /// solver forgets them all, then re-asserts only these refined ones from the
    /// pre-forget state — the sound analogue of the `shifts` / grow re-assertion.
    pub(super) size_effects: Vec<(u32, CsEffect)>,
    /// `(target_key, dividend_base_key, dividend_offset)` for a `target = (base +
    /// off) / k` (positive-literal `k`): the solver bounds `0 <= target <= base +
    /// off` **iff** it proves the dividend non-negative there (`q/k >= q` for a
    /// negative `q`, so the upper bound needs `base + off >= 0`). The
    /// difference-domain analogue of [`Self::masks`], for the sift-parent index
    /// `parent = (i - 1) / 2 < i`.
    pub(super) quotients: Vec<(u32, u32, i128)>,
    /// `(target_key, base_key, k, c)` for a `target = base * k + c` (`k >= 1`,
    /// `c >= 0`, either spelling of the scale): the solver bounds
    /// `target >= base + c >= 0` **iff** it proves the base non-negative *and*
    /// small enough that the product cannot wrap. The upward mirror of
    /// [`Self::quotients`], for the sift-child index `l = 2 * i + 1`.
    pub(super) products: Vec<(u32, u32, i128, i128)>,
}

/// A recognised call's proven effect on a container's `ContainerSize` term.
#[derive(Clone, Copy, Debug)]
pub(super) enum CsEffect {
    /// The call grows the size by **exactly** `k` (`k > 0`, an `add`-style
    /// append): shift the term's bounds by `+k` (`x <= size` becomes
    /// `x <= size - k`, i.e. `x < size` when `k >= 1`).
    Shift(i128),
    /// The call is non-shrinking but grows by an unknown amount (a read /
    /// write-in-place `set`/`get`): keep only the term's **lower** edges
    /// (`x - size <= c` survives, since `size` only grew), drop its upper edges.
    KeepLo,
}
