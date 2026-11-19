//! The per-node data model of the relational constraint-CFG.
//!
//! Split from [`super::cfg`] (the structured-HIR walker that *builds* the
//! graph) so the builder logic and the data it produces stay in focused
//! files: this module is pure data — the [`Payload`] each CFG node carries
//! into the solver's transfer function — with no walk logic of its own.

use axle_common::IntKind;
use axle_hir::HirNodeId;

use axle_sema_kernel::relational::{DiffKey, MaxBound};

use super::record::PendingRec;
use crate::hir_analyses::relational::container::grow::GrowRec;
use crate::hir_analyses::relational::domain::decompose::Selection;
use crate::hir_analyses::relational::domain::terms::Term;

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
    /// [`width_stamp`](crate::hir_analyses::relational::dataflow::width_stamp), never by the solver.
    pub(crate) own_via_narrowing_peel: bool,
    /// The key of `ContainerSize(arg)` when the argument is a bare place.
    pub(crate) container_size: Option<u32>,
}

/// A resolved call recorded while its node's payload is assembled, before the
/// builder has minted a node for it — a [`CallSiteRec`] without its node id.
///
/// The walk never chooses a node number: the record travels on the payload and
/// takes the id the builder gives that payload, so a node the builder declines
/// to mint (unreachable code) takes its call sites with it. Each field's meaning
/// is written once, here; [`CallSiteRec`] repeats none of it.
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

impl PendingCall {
    /// The record, now that the builder has given its node an id.
    pub(crate) fn at(self, node: usize) -> CallSiteRec {
        CallSiteRec {
            node,
            hir_node: self.hir_node,
            callee: self.callee,
            args: self.args,
            recv_fields: self.recv_fields,
        }
    }
}

/// A resolved call site recorded during the CFG build — the bridge the
/// interprocedural size entry-fact ([`crate::hir_analyses::relational::fault::interproc_fault`]) queries: at this
/// CFG node, for a candidate `(recv_pos, size_pos)` argument pair, does the
/// converged dataflow prove `arg[size_pos] <= ContainerSize(arg[recv_pos])`? The
/// per-arg keys are interned into the function's [`crate::hir_analyses::relational::domain::terms::KeyMap`] at
/// build time so the query rides the same key space as the solved facts.
///
/// Every field but `node` means exactly its [`PendingCall`] namesake.
pub(crate) struct CallSiteRec {
    /// The CFG node the call sits in — its in-state carries the proof.
    pub(crate) node: usize,
    /// See [`PendingCall`] — its `hir_node`.
    pub(crate) hir_node: HirNodeId,
    /// See [`PendingCall`] — its `callee`.
    pub(crate) callee: axle_hir::FunctionId,
    /// See [`PendingCall`] — its `args`.
    pub(crate) args: Vec<ArgKeys>,
    /// See [`PendingCall`] — its `recv_fields`.
    pub(crate) recv_fields: Vec<FieldKeys>,
}

/// A self-referential step `target := target + step` of a machine integer,
/// recorded with the kind the sum wraps in — the solver cannot recover the width
/// from a key.
#[derive(Clone, Copy)]
pub(crate) struct Shift {
    /// The stepped binding's difference key.
    pub(crate) key: u32,
    /// The signed amount added.
    pub(crate) step: i128,
    /// The integer kind of the binding, whose window the sum wraps in.
    pub(crate) kind: IntKind,
}

/// A recognised `slot = X & mask` — the two keys [`Payload::masks`] carries so
/// the solver can bound `slot` into `[0, mask]` once it proves `mask >= 0`.
#[derive(Clone, Copy)]
pub(crate) struct MaskRec {
    /// The key of the masked index — the AND's result.
    pub(crate) slot: u32,
    /// The key of the mask operand. Either side of the AND is a candidate, and
    /// the solver keeps this one's bound only where it proves it non-negative.
    pub(crate) mask: u32,
}

/// A recognised `target = (base + offset) / k` (`k` a positive literal) — the
/// keys [`Payload::quotients`] carries so the solver can bound `target` into
/// `[0, base + offset]` once it proves the dividend non-negative.
#[derive(Clone, Copy)]
pub(crate) struct QuotientRec {
    /// The key of the quotient — the division's result.
    pub(crate) target: u32,
    /// The key of the dividend's base; the dividend is `base + offset`.
    pub(crate) base: u32,
    /// The dividend's constant offset.
    pub(crate) offset: i128,
}

/// A recognised `target = base * scale + offset` (`scale >= 1`, `offset >= 0`)
/// — the keys [`Payload::products`] carries so the solver can bound
/// `target >= base + offset >= 0` once it proves the base non-negative and small
/// enough that the product cannot wrap.
#[derive(Clone, Copy)]
pub(crate) struct ProductRec {
    /// The key of the product — the scaling's result.
    pub(crate) target: u32,
    /// The key of the scaled base.
    pub(crate) base: u32,
    /// The constant multiplier `k`.
    pub(crate) scale: i128,
    /// The constant added after the scaling.
    pub(crate) offset: i128,
}

/// A recognised extremum `target = a < b ? a : b` (or its maximum mirror) — the
/// keys [`Payload::selections`] carries so the solver can add `target >= 0` once
/// it proves **both** arms non-negative. The arms are recorded in the ternary's
/// `then` / `else` order: neither is the smaller, the comparison decides which.
#[derive(Clone, Copy)]
pub(crate) struct SelectionRec {
    /// The key of the selected extremum.
    pub(crate) target: u32,
    /// The key of the `then` arm.
    pub(crate) then_arm: u32,
    /// The key of the `else` arm.
    pub(crate) else_arm: u32,
}

/// A recognised clamp `target = max(min(.., X), B)` or `target = min(max(.., X), B)`
/// — one candidate operand `X` of the inner call and the outer call's other
/// operand `B`, as [`Payload::clamps`] carries them.
///
/// The inner call alone bounds `target` on one side only where `B` does not
/// get in the way: `max(min(v, X), B)` is at most `X` when `X >= B`, and is `B`
/// when `X < B`. So the bound waits for the solved state to order the two.
#[derive(Clone, Copy)]
pub(crate) struct ClampRec {
    /// The key of the clamp's result.
    pub(crate) target: u32,
    /// The key of `X`'s term; `X` is `operand + operand_offset`.
    pub(crate) operand: u32,
    /// The constant offset of `X`.
    pub(crate) operand_offset: i128,
    /// The key of `B`'s term; `B` is `bound + bound_offset`.
    pub(crate) bound: u32,
    /// The constant offset of `B`.
    pub(crate) bound_offset: i128,
    /// The extremum the **outer** call takes: [`Selection::Max`] concludes
    /// `target <= X` once `B <= X`, [`Selection::Min`] concludes `target >= X`
    /// once `X <= B`.
    pub(crate) outer: Selection,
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
/// index-paired side table, so both take the id the builder mints for this node
/// and the two cannot fall out of step.
#[derive(Default)]
pub(crate) struct Payload {
    /// `true` when the node's statement carries a **field barrier** — a call
    /// that may mutate `self`'s fields, or an `&x` / closure / spawn that could
    /// rebind them (the `contains_field_barrier` scan). Every `Field`/`FieldLen`
    /// relation is killed there (the invariant, if any, is re-injected in the
    /// consumer).
    pub(crate) is_field_barrier: bool,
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
    /// `slot = X & mask` recognitions from this node: the
    /// solver bounds `slot` into `[0, mask]` at this node **iff** it can prove
    /// the mask non-negative there (Stage 2 masked-index elision).
    pub(crate) masks: Vec<MaskRec>,
    /// Grow-call candidates (`self.__m(self.F * k)`) — the capacity-doubling
    /// transfer, validated against the grow-helper set in the solver.
    pub(crate) grows: Vec<GrowRec>,
    /// Self-referential increments (`self.len = self.len + c`, `n--`): the
    /// solver **shifts** the binding's bounds by `c` instead of killing them,
    /// so `len < cap` becomes `len + 1 <= cap` — keeping only the edges the
    /// kind's wrap cannot break.
    pub(crate) shifts: Vec<Shift>,
    /// The size-effect a call at this node has on a container's `ContainerSize`
    /// term (`(container_size_key, effect)`). A call is a **barrier for every**
    /// `ContainerSize` term (a container may be mutated through an alias), so the
    /// solver forgets them all, then re-asserts only these refined ones from the
    /// pre-forget state — the sound analogue of the `shifts` / grow re-assertion.
    pub(crate) size_effects: Vec<(u32, CsEffect)>,
    /// Recognised `target = (base + offset) / k` quotients: the solver bounds
    /// `0 <= target <= base + offset` **iff** it proves the dividend
    /// non-negative there (`q/k >= q` for a negative `q`, so the upper bound
    /// needs `base + offset >= 0`). The difference-domain analogue of
    /// [`Self::masks`], for the sift-parent index `parent = (i - 1) / 2 < i`.
    pub(crate) quotients: Vec<QuotientRec>,
    /// Recognised `target = base * scale + offset` products (`scale >= 1`,
    /// `offset >= 0`, either spelling of the scale): the solver bounds
    /// `target >= base + offset >= 0` **iff** it proves the base non-negative
    /// *and* small enough that the product cannot wrap. The upward mirror of
    /// [`Self::quotients`], for the sift-child index `l = 2 * i + 1`.
    pub(crate) products: Vec<ProductRec>,
    /// Recognised `target = a < b ? a : b` extrema: the solver adds
    /// `target >= 0` **iff** it proves both arms non-negative there. The upper
    /// half (`target <= a`, `target <= b`) is unconditional and seeded directly;
    /// only this floor needs the state, so it joins [`Self::masks`] /
    /// [`Self::quotients`] as a conditional step.
    pub(crate) selections: Vec<SelectionRec>,
    /// Recognised clamps (`min` / `max` nested in each other): the solver adds
    /// the bound of each **iff** it proves the clamp's operand and its other
    /// bound ordered the way the bound needs. The unconditional half is seeded
    /// directly, as for [`Self::selections`].
    pub(crate) clamps: Vec<ClampRec>,
}

impl Payload {
    /// Whether the node may have rewritten a key a guarded access's edge names.
    /// The two barriers are read separately by the transfer, which forgets each
    /// key family its own way; a caller that only asks whether an edge may still
    /// be asserted wants the union.
    pub(crate) fn may_rewrite_tracked_keys(&self) -> bool {
        self.is_field_barrier || self.cs_barrier
    }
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
