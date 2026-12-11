//! Sema-stamped per-call-site effect summary read by codegen.
//!
//! A `Call` node carries the facts codegen needs *at the call site*, so
//! codegen reads them off the node it already holds instead of consulting
//! an external `HirNodeId`-keyed program map. This is the "sema decides,
//! codegen reads" contract (CONV-001): the analysis owns the decision, the
//! field carries it, and the two cannot drift.
//!
//! Per-*function* facts (whole-program purity, termination, arena usage)
//! are NOT here — codegen reads those at the callee's declaration, keyed
//! by its `FunctionId`, never at a `Call` node. Putting them here would
//! create a field with no reader and a future drift channel. The
//! call-site facts below are different: they depend on *this* call's
//! arguments (e.g. whether they could alias a caller local), so they
//! genuinely belong on the node, not the callee.

use std::num::NonZeroU32;

use super::unwind_edge::{UnwindCleanups, UnwindReplay, WithheldLevel, NOTHING_TO_REPLAY};
use super::{AccessBytes, HirLenSource, IntExtremum};
use crate::stmt::HirStmt;
use crate::tables::vector_math::VectorMath;
use crate::verdict::ProvenRange;

/// Whether sema proved this call is the syntactic tail of its function.
///
/// Stamped by `axle_sema_passes::hir_analyses::call_effects` from the
/// `tail_call` analysis's site set; codegen reads it to stamp the LLVM
/// `tail` qualifier (a hint, not `musttail`). Default `No` is the
/// conservative value before the analysis runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TailPosition {
    /// Not a recognised tail call — emit an ordinary call.
    #[default]
    No,
    /// `return f(args)` with by-value-scalar args — `tail`-qualifiable.
    Tail,
}

/// Whether a call may move a buffer its caller holds — free it, reallocate
/// it, or store another buffer's address where the caller keeps one.
///
/// Default [`CallerBuffers::MayMove`]: an unstamped call is read as one that
/// can, which costs a reload of each buffer pointer and never reads a stale
/// one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CallerBuffers {
    /// The call may move any buffer whose address reached it.
    #[default]
    MayMove,
    /// The call stores at most scalars into fields and elements, and frees and
    /// reallocates nothing: every buffer its caller holds stays where it was.
    Stay,
}

/// Whether control comes back from a call.
///
/// Stamped when the call is lowered, from the callee's catalogue row
/// ([`crate::HirFunction::never_returns`]), because the flow facts that read it
/// run while the rest of the body is still being lowered.
///
/// The query layer ([`crate::HirStmt::terminates`],
/// [`crate::HirExpr::diverges`]) reads it so that every consumer of "does this
/// path continue" answers the same way for a call that aborts the process.
///
/// Default [`CallReturn::Returns`] is the conservative value for narrowing and
/// definite assignment: the path is assumed to continue. A callee that is not a
/// catalogued runtime symbol — including a user wrapper around one — is always
/// `Returns`, since its body is not known when the caller is lowered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CallReturn {
    /// Control reaches the statement after the call.
    #[default]
    Returns,
    /// The callee ends the process (`exit`, `panicMsg`, the panic helpers): no
    /// statement after the call on this path runs.
    NeverReturns,
}

/// Per-call-site facts stamped on a [`HirCallExpr`](super::HirCallExpr).
///
/// Defaults to the pessimistic summary (no tail position, no claim about a
/// buffer's bytes); sema's `hir_analyses::call_effects` pass overwrites it,
/// and `hir_analyses::access_bytes` stamps [`Self::buffer_bytes`].
///
/// # Why the variable-length facts live here
///
/// The unwind cleanups and the argument bounds each describe one call, and a map
/// keyed by that call's node id cannot hold them: inlining a body into a call
/// site and monomorphising a generic template both renumber the nodes they copy,
/// so an entry is either orphaned (its fact lost) or reissued against an
/// unrelated node (its fact transplanted). For these two the loss is not a
/// missed optimisation — an unwind edge with no cleanups leaks every owned local
/// in the frame. Carried on the node, each travels with the call it describes.
///
/// The discharged fault is not carried here: it is a program-level bridge on
/// [`HirProgram`](crate::HirProgram) — the `discharged_faults` set — rebuilt
/// every compile alongside `call_interface_facts`, and read before any body is
/// renumbered.
///
/// Neither `Copy` nor `Eq`: [`Self::unwind_cleanups`] is a statement list, which
/// has no size known in advance and no equality (an [`crate::HirStmt`] is a tree
/// of spans and ids, not a value two of which are meaningfully "the same"). The
/// summary is read through a shared borrow at its one consumer, which is what a
/// call-site fact wants anyway.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CallEffect {
    /// Tail-position eligibility for the LLVM `tail` qualifier.
    pub tail_position: TailPosition,
    /// `true` when this call provably cannot mutate any caller-visible
    /// state codegen caches (locals tracked via `local_load_cache`,
    /// heap pointers via `heap_ptr_cache`) — so the caches survive
    /// across it. Holds for a non-throwing `Function` target whose
    /// args are all by-value scalars (no pointer could alias a caller
    /// local), for side-effect-free builtins, and for pure vector
    /// builtins; everything else (methods, ctors, throwing or
    /// pointer-arg calls) is conservatively `false`.
    ///
    /// Stamped by `axle_sema_passes::hir_analyses::call_effects`; codegen's
    /// `lower_call` clears the load cache exactly when this is `false`.
    /// Default `false` is the safe value: a call left unstamped clears
    /// the cache (correct, just unoptimised).
    pub preserves_caller_locals: bool,
    /// For a vector builtin that addresses a buffer (`load`, `store`,
    /// `storeCompressed`), the constant element count of `args[0]` when one is
    /// known: the verdict an element access to that buffer carries in
    /// `HirIndexExpr::len_source`, and the one that picks the GEP shape the lanes
    /// are addressed through. Stamped by `axle_sema_passes::hir_analyses::len_source`
    /// through [`Self::set_buffer_len`], read through [`Self::buffer_len`]; every
    /// other call keeps the default, unread.
    ///
    /// Compact on purpose: it sits beside the two flags above in their padding,
    /// so every call in the program does not grow for a fact a few carry.
    /// Not persisted: it rests on the declaring local of one build.
    #[serde(skip)]
    pub buffer_elements: BufferElementCount,
    /// For a vector builtin that addresses a buffer (`load`, `store`,
    /// `storeCompressed`): what its lanes may claim about the bytes of
    /// `args[0]` — the verdict an index into that buffer carries in its own
    /// `bytes`. Stamped by `axle_sema_passes::hir_analyses::access_bytes` and read by
    /// codegen's alias tag; every other call keeps the default, unread.
    ///
    /// Defaults to [`AccessBytes::Reinterpreted`], which states nothing.
    #[serde(default)]
    pub buffer_bytes: AccessBytes,
    /// Whether control comes back from this call. Written by
    /// [`Self::set_returns`] from call lowering and read through
    /// [`Self::never_returns`].
    #[serde(default)]
    pub returns: CallReturn,

    /// What this call site accumulated beyond its always-present fields.
    ///
    /// Boxed and absent by default: an unwind cleanup list and a per-argument
    /// range are stamped on a minority of calls, while `CallEffect` sits inline
    /// in every call node — carried inline, the two would widen every `HirExpr`
    /// in the program for facts most of them never hold. `None` and "nothing
    /// proved anywhere" are the same statement, so the absent case needs no
    /// allocation.
    ///
    /// Not persisted: each of the two is proved against the callers and frame
    /// of one build, and a serialised body is re-lowered into a compilation that
    /// never examined them. A fresh build starts at the conservative default of
    /// each — no cleanups replayed on the unwind edge, nothing proved about any
    /// argument.
    #[serde(skip)]
    pub site: Option<Box<CallSiteFacts>>,
}

/// The call-site facts that are absent on most calls, grouped so
/// [`CallEffect`] can hold them behind one pointer.
///
/// They live on the node rather than in a `HirNodeId`-keyed table for one
/// reason: a cloned subtree gets fresh ids, so a table entry does not follow
/// the clone and the fact is silently lost — an unwind edge that replays no
/// cleanup leaks every owned local in the frame. A field is copied with the
/// node it describes.
// Not serialised: the whole group is `#[serde(skip)]` on `CallEffect`,
// because neither fact means anything in another compilation.
#[derive(Debug, Clone, Default)]
pub struct CallSiteFacts {
    /// The owned-local scope-exit cleanups live at this call, and the set they
    /// belong to — the same [`crate::UnwindCleanups`] an allocation or an
    /// `await` carries, so the two carriers of one fact have one shape.
    ///
    /// The normal-exit edge runs these as ordinary statements; the unwind edge
    /// bypasses the statement list, so without them every owned local in the
    /// frame leaks.
    pub unwind_cleanups: UnwindCleanups,
    /// What the interval analysis proved about each argument, positionally —
    /// entry `i` describes `args[i]`. Either empty or exactly as long as the
    /// argument list; read through [`CallEffect::arg_range`].
    ///
    /// The value alone, with no provenance: [`ProvenRange::ProvenButInert`]
    /// already carries the withheld-announcement verdict, so nothing asks which
    /// pass concluded the bound.
    pub arg_ranges: Vec<ProvenRange>,
    /// The math routine this call computes, when the runtime also carries it
    /// over whole vectors; read through [`CallEffect::vector_math`].
    ///
    /// Stamped where the primitive method is resolved, the one place that
    /// knows which routine `x.sin()` is. Codegen offers the kernels on such a
    /// call from a function in `FpMode::Fast`.
    pub vector_math: Option<VectorMath>,
    /// Which operand a signed `min` / `max` call returns; read through
    /// [`CallEffect::int_extremum`].
    ///
    /// Stamped where the primitive method is resolved, the one place that
    /// knows `a.min(b)` picks one of its two arguments. The interval
    /// interpreter and the relational graph bound the result by the operands.
    pub int_extremum: Option<IntExtremum>,
    /// Whether a call that does not preserve the caller's locals may move a
    /// buffer the caller holds; read through [`CallEffect::caller_buffers`],
    /// written through [`CallEffect::set_caller_buffers`].
    ///
    /// Stamped by `axle_sema_passes::hir_analyses::call_effects` on such calls alone,
    /// and only a `Stay` allocates the group: an absent group answers `MayMove`,
    /// which drops every cached buffer pointer.
    pub caller_buffers: CallerBuffers,
}

impl CallEffect {
    /// What was proved about argument `index`, or
    /// [`crate::ProvenRange::Unknown`] when nothing was — including every
    /// position of an empty `CallSiteFacts::arg_ranges`.
    ///
    /// Consumers read arguments through this rather than indexing directly, so
    /// a list that is empty because no analysis ran and a list that is short
    /// because the argument count changed both answer "nothing proved" instead
    /// of panicking or claiming a neighbour's bound.
    pub fn arg_range(&self, index: usize) -> ProvenRange {
        self.site
            .as_ref()
            .and_then(|f| f.arg_ranges.get(index))
            .copied()
            .unwrap_or_default()
    }

    /// Stamp [`Self::tail_position`]; `hir_analyses::call_effects` alone
    /// concludes it.
    pub fn set_tail_position(&mut self, tail_position: TailPosition) {
        self.tail_position = tail_position;
    }

    /// Stamp [`Self::preserves_caller_locals`]; `hir_analyses::call_effects`
    /// alone concludes it.
    pub fn set_preserves_caller_locals(&mut self, preserves_caller_locals: bool) {
        self.preserves_caller_locals = preserves_caller_locals;
    }

    /// Stamp [`CallSiteFacts::caller_buffers`]; `hir_analyses::call_effects`
    /// alone concludes it. A `MayMove` allocates nothing: it is what an absent
    /// group already answers.
    pub fn set_caller_buffers(&mut self, caller_buffers: CallerBuffers) {
        match caller_buffers {
            CallerBuffers::Stay => self.site_mut().caller_buffers = CallerBuffers::Stay,
            CallerBuffers::MayMove => {
                if let Some(site) = self.site.as_mut() {
                    site.caller_buffers = CallerBuffers::MayMove;
                }
            }
        }
    }

    /// Whether this call may move a buffer its caller holds; `MayMove` when
    /// nothing was stamped.
    pub fn caller_buffers(&self) -> CallerBuffers {
        self.site
            .as_ref()
            .map_or(CallerBuffers::MayMove, |site| site.caller_buffers)
    }

    /// Stamp [`Self::buffer_bytes`]; `hir_analyses::access_bytes` alone
    /// concludes it.
    pub fn set_buffer_bytes(&mut self, buffer_bytes: AccessBytes) {
        self.buffer_bytes = buffer_bytes;
    }

    /// Stamp [`Self::buffer_len`]; `hir_analyses::len_source` alone concludes
    /// it. Only a constant is kept: the lanes are unchecked, so a header answer
    /// would guard nothing and address the buffer as `Unknown` does, and a
    /// count past 32 bits reads as unknown too.
    pub fn set_buffer_len(&mut self, buffer_len: HirLenSource) {
        self.buffer_elements = BufferElementCount::of(buffer_len);
    }

    /// Where the element count of a lane access's buffer comes from.
    pub fn buffer_len(&self) -> HirLenSource {
        self.buffer_elements.len_source()
    }

    /// Stamp whether control comes back from this call. The one writer of
    /// [`Self::returns`], called from call lowering.
    pub fn set_returns(&mut self, returns: CallReturn) {
        self.returns = returns;
    }

    /// `true` when the callee never hands control back, so the path ends here.
    pub fn never_returns(&self) -> bool {
        self.returns == CallReturn::NeverReturns
    }

    /// The cleanups the unwind edge must replay; empty when none were stamped.
    pub fn unwind_cleanups(&self) -> &[HirStmt] {
        self.site.as_ref().map_or(&[], |f| &f.unwind_cleanups.stmts)
    }

    /// [`Self::unwind_cleanups`] with the set it belongs to and the withheld
    /// list — the one value an unwind-arm emitter takes, built through the same
    /// [`UnwindCleanups::replay`] a raising node's edge uses.
    pub fn unwind_replay(&self) -> UnwindReplay<'_> {
        match self.site.as_deref() {
            Some(facts) => facts.unwind_cleanups.replay(),
            None => NOTHING_TO_REPLAY,
        }
    }

    /// Stamp the cleanups this call owes once its exception has crossed every
    /// `finally` and leaves the frame. Only a call carries them — the other
    /// raising shapes leave the owed locals unreleased on that path, a leak.
    ///
    /// Replaces what the call carried, so an empty list clears an earlier stamp;
    /// a call that carries no site facts yet allocates none for an empty list.
    pub fn set_unwind_withheld(&mut self, withheld: &[WithheldLevel]) {
        match self.site.as_mut() {
            Some(site) => site.unwind_cleanups.withheld = withheld.to_vec(),
            None if withheld.is_empty() => {}
            None => self.site_mut().unwind_cleanups.withheld = withheld.to_vec(),
        }
    }

    /// The math routine this call computes, when the runtime carries it as a
    /// vector kernel.
    pub fn vector_math(&self) -> Option<VectorMath> {
        self.site.as_ref().and_then(|facts| facts.vector_math)
    }

    /// Stamp `CallSiteFacts::vector_math`. The one writer is the primitive
    /// method dispatch; a call that is no such routine allocates nothing.
    pub fn set_vector_math(&mut self, routine: Option<VectorMath>) {
        match (self.site.as_mut(), routine) {
            (Some(site), _) => site.vector_math = routine,
            (None, None) => {}
            (None, Some(_)) => self.site_mut().vector_math = routine,
        }
    }

    /// Which operand this call returns, when it is a signed `min` / `max`.
    pub fn int_extremum(&self) -> Option<IntExtremum> {
        self.site.as_ref().and_then(|facts| facts.int_extremum)
    }

    /// Stamp `CallSiteFacts::int_extremum`. The one writer is the primitive
    /// method dispatch; a call that is no such routine allocates nothing.
    pub fn set_int_extremum(&mut self, extremum: Option<IntExtremum>) {
        match (self.site.as_mut(), extremum) {
            (Some(site), _) => site.int_extremum = extremum,
            (None, None) => {}
            (None, Some(_)) => self.site_mut().int_extremum = extremum,
        }
    }

    /// The site facts, allocating the default set on first write. The only way
    /// a pass stamps this call.
    pub fn site_mut(&mut self) -> &mut CallSiteFacts {
        self.site.get_or_insert_with(Box::default)
    }
}

/// A buffer's constant element count, held in four bytes.
///
/// A lane access needs only "this many elements" or "unknown". A count of zero,
/// or one that does not fit in 32 bits, reads as unknown: the direction that
/// keeps the flat address and its guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BufferElementCount {
    count: Option<NonZeroU32>,
}

impl BufferElementCount {
    /// The compact form of `source`; anything but a representable constant is
    /// unknown.
    fn of(source: HirLenSource) -> Self {
        let count = match source {
            HirLenSource::Const(n) => u32::try_from(n).ok().and_then(NonZeroU32::new),
            HirLenSource::Unknown | HirLenSource::Header => None,
        };
        BufferElementCount { count }
    }

    /// The count as the length source an element access reads.
    fn len_source(self) -> HirLenSource {
        match self.count {
            Some(n) => HirLenSource::Const(u64::from(n.get())),
            None => HirLenSource::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_sema_kernel::interval::Interval;

    use super::*;
    use crate::stmt::HirStmtKind;
    use crate::verdict::ProvenRange;

    #[test]
    fn test_call_effect_default_claims_nothing_at_the_site() {
        let e = CallEffect::default();
        assert_eq!(e.tail_position, TailPosition::No);
        assert!(!e.preserves_caller_locals);
        assert!(e.site.is_none(), "an unstamped call allocates nothing");
        assert_eq!(e.caller_buffers(), CallerBuffers::MayMove);
        assert!(!e.never_returns(), "an unstamped call is assumed to return");
        assert!(e.unwind_cleanups().is_empty());
    }

    /// Only a `Stay` allocates the group; a `MayMove` over a stamped `Stay`
    /// takes it back.
    #[test]
    fn test_set_caller_buffers_allocates_only_for_stay() {
        let mut e = CallEffect::default();
        e.set_caller_buffers(CallerBuffers::MayMove);
        assert!(e.site.is_none(), "MayMove is what an absent group answers");
        e.set_caller_buffers(CallerBuffers::Stay);
        assert_eq!(e.caller_buffers(), CallerBuffers::Stay);
        e.set_caller_buffers(CallerBuffers::MayMove);
        assert_eq!(e.caller_buffers(), CallerBuffers::MayMove);
    }

    #[test]
    fn test_arg_range_answers_unknown_past_the_end_of_the_list() {
        // The failure this closes: an argument list that grew past the stamped
        // ranges reading a neighbour's bound, or panicking on the index.
        assert_eq!(CallEffect::default().arg_range(0), ProvenRange::Unknown);
        let mut e = CallEffect::default();
        e.site_mut().arg_ranges = vec![ProvenRange::Proven(Interval::range(0, 4))];
        assert_eq!(e.arg_range(0), ProvenRange::Proven(Interval::range(0, 4)));
        assert_eq!(e.arg_range(1), ProvenRange::Unknown);
    }

    /// A restamp replaces the list: an empty one clears what an earlier reading
    /// left, and on a call with no site facts it allocates none.
    #[test]
    fn test_set_unwind_withheld_with_an_empty_list_clears_an_earlier_stamp() {
        let owed = [WithheldLevel {
            stmts: vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
        }];
        let mut e = CallEffect::default();
        e.set_unwind_withheld(&[]);
        assert!(e.site.is_none(), "an empty list stamps nothing");
        e.set_unwind_withheld(&owed);
        assert_eq!(e.unwind_replay().withheld.len(), 1);
        e.set_unwind_withheld(&[]);
        assert!(e.unwind_replay().withheld.is_empty());
    }

    #[test]
    fn test_call_effect_default_claims_no_buffer_bytes_and_no_vector_math() {
        let e = CallEffect::default();
        assert_eq!(e.buffer_bytes, AccessBytes::Reinterpreted);
        assert_eq!(e.vector_math(), None);
    }

    #[test]
    fn test_set_returns_never_returns_follows_the_last_stamp() {
        let mut e = CallEffect::default();
        e.set_returns(CallReturn::NeverReturns);
        assert!(e.never_returns());
        e.set_returns(CallReturn::Returns);
        assert!(!e.never_returns());
    }

    /// An inert proof is still a bound: withholding it from announcement does
    /// not make an argument unknown to the consumer that reads it.
    #[test]
    fn test_arg_range_reads_a_proven_but_inert_bound_as_the_bound() {
        let mut e = CallEffect::default();
        e.site_mut().arg_ranges = vec![ProvenRange::ProvenButInert(Interval::range(0, 4))];
        assert_eq!(
            e.arg_range(0),
            ProvenRange::ProvenButInert(Interval::range(0, 4))
        );
    }

    /// A second borrow of the site must not reset the facts an earlier one stamped.
    #[test]
    fn test_site_mut_allocates_once_and_keeps_facts_on_a_second_borrow() {
        let mut e = CallEffect::default();
        e.site_mut().arg_ranges = vec![ProvenRange::Proven(Interval::range(0, 4))];
        let _ = e.site_mut();
        assert_eq!(e.arg_range(0), ProvenRange::Proven(Interval::range(0, 4)));
    }

    #[test]
    fn test_set_vector_math_none_on_a_bare_call_allocates_nothing() {
        let mut e = CallEffect::default();
        e.set_vector_math(None);
        assert!(e.site.is_none());
    }

    #[test]
    fn test_set_vector_math_reads_back_the_routine_stamped() {
        let mut e = CallEffect::default();
        e.set_vector_math(Some(VectorMath::SinF32));
        assert_eq!(e.vector_math(), Some(VectorMath::SinF32));
    }

    #[test]
    fn test_set_int_extremum_reads_back_and_none_on_a_bare_call_allocates_nothing() {
        let mut e = CallEffect::default();
        e.set_int_extremum(None);
        assert!(e.site.is_none());
        assert_eq!(e.int_extremum(), None);
        e.set_int_extremum(Some(IntExtremum::Min));
        assert_eq!(e.int_extremum(), Some(IntExtremum::Min));
    }

    #[test]
    fn test_set_vector_math_none_clears_an_earlier_routine() {
        let mut e = CallEffect::default();
        e.set_vector_math(Some(VectorMath::CosF32));
        e.set_vector_math(None);
        assert_eq!(e.vector_math(), None);
    }

    #[test]
    fn test_unwind_replay_without_a_site_replays_nothing() {
        let e = CallEffect::default();
        let replay = e.unwind_replay();
        assert!(replay.stmts.is_empty());
        assert!(replay.withheld.is_empty());
    }

    #[test]
    fn test_unwind_cleanups_reads_back_the_statements_stamped_on_the_site() {
        let mut e = CallEffect::default();
        e.site_mut().unwind_cleanups.stmts = vec![HirStmt::new(HirStmtKind::Break, Span::dummy())];
        assert_eq!(e.unwind_cleanups().len(), 1);
    }

    /// Restamping the withheld levels leaves the cleanup statements of the same
    /// site alone: the two lists are separate facts of one call.
    #[test]
    fn test_set_unwind_withheld_keeps_the_cleanup_statements_of_the_site() {
        let mut e = CallEffect::default();
        e.site_mut().unwind_cleanups.stmts = vec![HirStmt::new(HirStmtKind::Break, Span::dummy())];
        e.set_unwind_withheld(&[WithheldLevel {
            stmts: vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
        }]);
        assert_eq!(e.unwind_cleanups().len(), 1);
        assert_eq!(e.unwind_replay().withheld.len(), 1);
    }
}
