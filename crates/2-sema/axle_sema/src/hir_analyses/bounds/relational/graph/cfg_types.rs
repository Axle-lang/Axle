//! The per-node data model of the relational constraint-CFG.
//!
//! Split from [`crate::hir_analyses::relational::cfg`] (the structured-HIR walker that *builds* the
//! graph) so the builder logic and the data it produces stay in focused
//! files: this module is pure data — the [`Payload`] each CFG node carries
//! into the solver's transfer function — with no walk logic of its own.

use axle_hir::HirNodeId;

use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::grow::GrowRec;
use crate::hir_analyses::relational::record::PendingRec;
use crate::hir_analyses::relational::terms::Term;

/// What one argument of a resolved call contributes to the entry-fact query and
/// to the get/set fault discharge.
///
/// Each field is independently `None` when the argument is not a trackable
/// binding / place, or the key cap was hit — a missing field only ever costs a
/// proof, never soundness.
#[derive(Clone, Copy, Default)]
pub(crate) struct ArgKeys {
    /// The argument's own difference key, as an index / size operand — a bare
    /// binding, or the binding under a peeled value-preserving cast.
    pub(crate) own: Option<u32>,
    /// `own` was reached through a **narrowing** cast that `size_ctx`'s width
    /// gate admitted (`X as TP`, `TP >= the receiver's size width`).
    ///
    /// Carried to the point where the obligation's verdict is known, because
    /// only there do both halves of the width witness exist: the gate says the
    /// cast cannot truncate anything the size bounds, and the verdict says this
    /// index *is* bounded by the size. Read by
    /// [`width_stamp`](crate::hir_analyses::bounds::relational::width_stamp), never by the solver.
    pub(crate) own_via_narrowing_peel: bool,
    /// The key of `ContainerSize(arg)` when the argument is a bare place.
    pub(crate) container_size: Option<u32>,
}

/// A resolved call recorded while its node's payload is assembled, before the
/// builder has minted a node for it — a [`CallSiteRec`] without its node id.
///
/// The walk never chooses a node number: the record travels on the payload and
/// takes the id the builder gives that payload, so a node the builder declines
/// to mint (unreachable code) takes its call sites with it.
pub(crate) struct PendingCall {
    /// The call expression's HIR id.
    pub(crate) hir_node: HirNodeId,
    /// The resolved callee.
    pub(crate) callee: axle_hir::FunctionId,
    /// Per argument position, its [`ArgKeys`].
    pub(crate) args: Vec<ArgKeys>,
    /// Per field index of the **receiver**, the caller-local keys naming that
    /// field and its length — what binds a callee's `self.<f>` to the storage
    /// the caller wrote. Empty for a free-function call, and short whenever the
    /// caller holds no key for a field: a missing entry costs a proof only.
    pub(crate) recv_fields: Vec<FieldKeys>,
}

/// A resolved call site recorded during the CFG build — the bridge the
/// interprocedural size entry-fact ([`crate::hir_analyses::relational::interproc_fault`]) queries: at this
/// CFG node, for a candidate `(recv_pos, size_pos)` argument pair, does the
/// converged dataflow prove `arg[size_pos] <= ContainerSize(arg[recv_pos])`? The
/// per-arg keys are interned into the function's [`crate::hir_analyses::relational::terms::KeyMap`] at
/// build time so the query rides the same key space as the solved facts.
pub(crate) struct CallSiteRec {
    /// The CFG node the call sits in — its in-state carries the proof.
    pub(crate) node: usize,
    /// The call expression's HIR id — the stable key the syntactic and dataflow
    /// proof sources align on (a caller the CFG bails on still has a syntactic
    /// call site under the same id).
    pub(crate) hir_node: HirNodeId,
    /// The resolved callee — what makes that function's *summary* instantiable
    /// here, as opposed to merely knowing a call happened.
    pub(crate) callee: axle_hir::FunctionId,
    /// Per argument position, its [`ArgKeys`].
    pub(crate) args: Vec<ArgKeys>,
    /// Per field index of the **receiver**, the caller-local keys naming that
    /// field and its length — what binds a callee's `self.<f>` to the storage
    /// the caller wrote. Empty for a free-function call, and short whenever the
    /// caller holds no key for a field: a missing entry costs a proof only.
    pub(crate) recv_fields: Vec<FieldKeys>,
}

/// The caller-local keys for one field of a call's receiver.
#[derive(Clone, Copy, Default)]
pub(crate) struct FieldKeys {
    /// `<receiver>.<f>` — the scalar field itself.
    pub(crate) own: Option<u32>,
    /// `(<receiver>.<f>).length` — the element count of a buffer field.
    pub(crate) len: Option<u32>,
}

/// Everything one CFG node carries: the relational facts the solver's transfer
/// function consumes, and the records that name the node.
///
/// The records travel *with* the payload rather than beside it in an
/// index-paired side table, so the id they end up carrying is the one the
/// builder minted for this payload — the walk never picks a node number, and
/// two lists can no longer fall out of step.
#[derive(Default)]
pub(crate) struct Payload {
    /// `true` when the node's statement contains a call, which may mutate
    /// `self`'s fields — every `Field`/`FieldLen` relation is killed there (the
    /// invariant, if any, is re-injected in the consumer).
    pub(crate) has_call: bool,
    /// `true` when the node contains **any** call — the barrier that forgets
    /// every `ContainerSize` term (a container may be mutated through an
    /// alias), the recorded per-arg [`Self::size_effects`] then re-asserting
    /// the refined ones. Set only when a `SizeCtx` is threaded (the elision
    /// path).
    pub(crate) cs_barrier: bool,
    /// The index accesses described as part of this node, each awaiting the id
    /// the builder mints for it.
    pub(crate) accesses: Vec<PendingRec>,
    /// The resolved call sites described as part of this node, likewise.
    pub(crate) calls: Vec<PendingCall>,
    /// Difference edges this node assumes (a branch guard). Added to the state.
    pub(crate) assume: Vec<(DiffKey, MaxBound)>,
    /// Bindings written here — every relation naming one is invalidated.
    pub(crate) writes: Vec<Term>,
    /// Keys **rebound** here to a distinct value (`i = parent`, not a
    /// self-shift): the solver *eliminates* (projects out) each one before the
    /// write's kill, so a bound held only transitively through the old value
    /// (`parent ≤ i ≤ len`) is materialised as a direct edge (`parent ≤ len`)
    /// that survives the kill. A subset of [`Self::writes`]; a self-shift
    /// (`i = i - 1`) is handled by [`Self::shifts`] instead and is never here.
    pub(crate) projects: Vec<u32>,
    /// `(index_key, mask_field_key)` pairs from `idx = X & self.<field>`: the
    /// solver bounds `idx` into `[0, field]` at this node **iff** it can prove
    /// the field non-negative there (Stage 2 masked-index elision).
    pub(crate) masks: Vec<(u32, u32)>,
    /// Grow-call candidates (`self.__m(self.F * k)`) — the capacity-doubling
    /// transfer, validated against the grow-helper set in the solver.
    pub(crate) grows: Vec<GrowRec>,
    /// `(field_key, offset)` self-referential field increments (`self.len =
    /// self.len + c`): the solver **shifts** the field's bounds by `c` instead
    /// of killing them, so `len < cap` becomes `len + 1 <= cap`.
    pub(crate) shifts: Vec<(u32, i128)>,
    /// The size-effect a call at this node has on a container's `ContainerSize`
    /// term (`(container_size_key, effect)`). A call is a **barrier for every**
    /// `ContainerSize` term (a container may be mutated through an alias), so the
    /// solver forgets them all, then re-asserts only these refined ones from the
    /// pre-forget state — the sound analogue of the `shifts` / grow re-assertion.
    pub(crate) size_effects: Vec<(u32, CsEffect)>,
    /// `(target_key, dividend_base_key, dividend_offset)` for a `target = (base +
    /// off) / k` (positive-literal `k`): the solver bounds `0 <= target <= base +
    /// off` **iff** it proves the dividend non-negative there (`q/k >= q` for a
    /// negative `q`, so the upper bound needs `base + off >= 0`). The
    /// difference-domain analogue of [`Self::masks`], for the sift-parent index
    /// `parent = (i - 1) / 2 < i`.
    pub(crate) quotients: Vec<(u32, u32, i128)>,
    /// `(target_key, base_key, k, c)` for a `target = base * k + c` (`k >= 1`,
    /// `c >= 0`, either spelling of the scale): the solver bounds
    /// `target >= base + c >= 0` **iff** it proves the base non-negative *and*
    /// small enough that the product cannot wrap. The upward mirror of
    /// [`Self::quotients`], for the sift-child index `l = 2 * i + 1`.
    pub(crate) products: Vec<(u32, u32, i128, i128)>,
    /// `(target_key, a_key, b_key)` for a `target = a < b ? a : b` minimum: the
    /// solver adds `target >= 0` **iff** it proves both operands non-negative
    /// there. The upper half (`target <= a`, `target <= b`) is unconditional and
    /// seeded directly; only this floor needs the state, so it joins
    /// [`Self::masks`] / [`Self::quotients`] as a conditional step.
    pub(crate) selections: Vec<(u32, u32, u32)>,
}

/// A recognised call's proven effect on a container's `ContainerSize` term.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CsEffect {
    /// The call grows the size by **exactly** `k` (`k > 0`, an `add`-style
    /// append): shift the term's bounds by `+k` (`x <= size` becomes
    /// `x <= size - k`, i.e. `x < size` when `k >= 1`).
    Shift(i128),
    /// The call is non-shrinking but grows by an unknown amount (a read /
    /// write-in-place `set`/`get`): keep only the term's **lower** edges
    /// (`x - size <= c` survives, since `size` only grew), drop its upper edges.
    KeepLo,
}
