//! Write doors (CONV-040) for the facts `hir_analyses` stamps on functions,
//! locals, loops, accesses and allocations.
//!
//! Each field stays `pub` so `..Default::default()` literals keep compiling;
//! the door is what names its writer: `git grep set_<fact>` lists every pass
//! that concludes it. A door that is the plain assignment says so: the last
//! write wins, and the pass restates the fact on every run. A fact more than
//! one pass writes states, on its door, which writer may overwrite which — and
//! a fact whose writers disagree on credit merges through
//! [`Stamped::merged_with`] with the rule its value type owns.
//! `docs/internal/sema/analyses/lowering-stamps.md` lists the rule of each.

use std::collections::HashSet;

use axle_common::DataInit;
use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::tables::intrinsics::IntrinsicLowering;
use axle_hir_core::verdict::{
    AccessBytes, ArrayCountCheck, ArrayCountProof, BoundsCheckPolicy, CallConvention, CountCeiling,
    FailureRecord, HirAllocStrategy, HirLenSource, HirTripCount, IndexSignedness, InlineHint,
    InlineRequest, LoopUnrollDirective, ResultAlias, Retention, UnwindOwner,
};

use crate::expr::{
    HirAllocation, HirArenaAllocation, HirArrayLen, HirExprKind, HirIndexExpr, HirLValue,
    HirNewArray,
};
use crate::program::{AnalysesRun, HirFunction, HirLocal, HirProgram};
use crate::stmt::{HirForOfStmt, HirLoopMeta, InclusiveStep, LoopRole};

/// Whether an array-form write door found the form it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayFormWrite {
    /// The expression was the form and carries the value.
    Written,
    /// The expression is another form; nothing changed.
    NotThisForm,
}

impl ArrayFormWrite {
    /// Whether the door found its form.
    pub fn was_written(self) -> bool {
        match self {
            ArrayFormWrite::Written => true,
            ArrayFormWrite::NotThisForm => false,
        }
    }
}

impl HirFunction {
    /// Stamp [`Self::uses_arena`]; `hir_analyses::arena_usage` alone concludes it.
    pub fn set_uses_arena(&mut self, uses_arena: bool) {
        self.uses_arena = uses_arena;
    }

    /// Stamp [`Self::nonneg_locals`]; `hir_analyses::index_signedness` alone
    /// concludes it. A consumer wanting a richer set unions its own proof on top
    /// and does not write it back.
    pub fn set_nonneg_locals(&mut self, nonneg_locals: HashSet<LocalId>) {
        self.nonneg_locals = nonneg_locals;
    }

    /// Stamp [`Self::uses_arena_finalizers`]; `hir_analyses::arena_usage` alone
    /// concludes it, from the same walk as [`Self::uses_arena`].
    pub fn set_uses_arena_finalizers(&mut self, uses_arena_finalizers: bool) {
        self.uses_arena_finalizers = uses_arena_finalizers;
    }

    /// Stamp [`Self::receiver_retention`]; `hir_passes::memory::retention`
    /// alone concludes it.
    pub fn set_receiver_retention(&mut self, receiver_retention: Retention) {
        self.receiver_retention = receiver_retention;
    }

    /// Stamp [`Self::result_alias`]; `hir_passes::memory::result_alias` alone
    /// concludes it.
    pub fn set_result_alias(&mut self, result_alias: ResultAlias) {
        self.result_alias = result_alias;
    }

    /// Stamp [`Self::unwind_owner`]; `drop_insertion`'s prologue
    /// (`program/unwind_owners.rs`) alone concludes it.
    pub fn set_unwind_owner(&mut self, unwind_owner: Option<UnwindOwner<u32>>) {
        self.unwind_owner = unwind_owner;
    }

    /// Stamp [`Self::failure_record`]; `hir_analyses::failure_record` alone
    /// concludes it.
    pub fn set_failure_record(&mut self, failure_record: FailureRecord) {
        self.failure_record = failure_record;
    }

    /// Stamp [`Self::call_convention`]; `hir_analyses::abi::call_convention` alone
    /// concludes it.
    pub fn set_call_convention(&mut self, call_convention: CallConvention) {
        self.call_convention = call_convention;
    }

    /// Stamp [`Self::ctor_inits_all`]; `hir_analyses::ctor_init` alone concludes it.
    pub fn set_ctor_inits_all(&mut self, ctor_inits_all: bool) {
        self.ctor_inits_all = ctor_inits_all;
    }

    /// Stamp [`Self::inline_hint`]; `hir_analyses::inline_decision` alone concludes it.
    pub fn set_inline_hint(&mut self, inline_hint: InlineHint) {
        self.inline_hint = inline_hint;
    }

    /// Ask that every caller fold this body, as `@inline(always)` does: codegen
    /// turns it into `alwaysinline` at every optimisation level, and the journal
    /// files it as the compiler's request.
    ///
    /// For a body whose size the cost model never sees fairly, since the call
    /// that ought to fold it is one of several: `simd_multiversion` asks it of
    /// a copy a loop of another copy calls on every iteration. The caller owns
    /// the legality, as `inline_decision` does for an authored request: a call
    /// cycle is a hard LLVM error.
    pub fn demand_inlining(&mut self) {
        self.inline_request = InlineRequest::Demanded;
        self.inline_hint = InlineHint::Always;
    }

    /// Stamp [`Self::tail_expr_returns`]; `hir_analyses::tail_expr` alone concludes it.
    pub fn set_tail_expr_returns(&mut self, tail_expr_returns: bool) {
        self.tail_expr_returns = tail_expr_returns;
    }

    /// Stamp [`Self::intrinsic`]; `hir_analyses::intrinsic_lowering` alone concludes it.
    pub fn set_intrinsic(&mut self, intrinsic: Option<IntrinsicLowering>) {
        self.intrinsic = intrinsic;
    }

    /// Stamp [`Self::is_template_body`]; `hir_analyses::template_body` alone concludes it.
    pub fn set_is_template_body(&mut self, is_template_body: bool) {
        self.is_template_body = is_template_body;
    }

    /// Stamp [`Self::returns_owned_string`]; `hir_analyses::returns_owned_string`
    /// alone concludes it, from the fixpoint over the whole program.
    pub fn set_returns_owned_string(&mut self, returns_owned_string: bool) {
        self.returns_owned_string = returns_owned_string;
    }
}

impl HirLocal {
    /// Stamp [`Self::owns_ffi_string`]; `hir_analyses::ffi_string_ownership`
    /// alone concludes it.
    pub fn set_owns_ffi_string(&mut self, owns_ffi_string: bool) {
        self.owns_ffi_string = owns_ffi_string;
    }

    /// Stamp [`Self::static_buf_count`] with the constant count the declaring
    /// initialiser fixes; `hir_builder::stmt::var_decl` alone concludes it, once,
    /// when the local is declared.
    ///
    /// Never rewritten afterwards, and that is the invariant: the count names
    /// the first buffer the local held, so a write after a re-binding would
    /// describe a buffer the local no longer holds and un-guard every access
    /// through it. A re-bound local is the reader's refusal
    /// (`axle_sema_facts::place::counts::BufferCounts`), never a second write.
    pub fn set_static_buf_count(&mut self, static_buf_count: Option<u64>) {
        self.static_buf_count = static_buf_count;
    }
}

impl HirLoopMeta {
    /// Stamp [`Self::arena_per_iteration`]; `hir_analyses::loop_arena_scope`
    /// alone concludes it.
    pub fn set_arena_per_iteration(&mut self, arena_per_iteration: bool) {
        self.arena_per_iteration = arena_per_iteration;
    }

    /// Stamp [`Self::arena_finalizers_per_iteration`];
    /// `hir_analyses::loop_arena_scope` alone concludes it, beside
    /// [`Self::arena_per_iteration`], which it implies.
    pub fn set_arena_finalizers_per_iteration(&mut self, arena_finalizers_per_iteration: bool) {
        self.arena_finalizers_per_iteration = arena_finalizers_per_iteration;
    }

    /// Stamp [`Self::trip_count`]; an unconditional write, so the order of the
    /// writers is the rule. `hir_analyses::trip_count` assigns first (the
    /// schedule runs it before the range pass) with the exact count of a literal
    /// range, and the range interpreter writes after it only when the ceiling
    /// its intervals give is tighter than the stamp already there.
    pub fn set_trip_count(&mut self, trip_count: HirTripCount) {
        self.trip_count = trip_count;
    }

    /// Stamp [`Self::inclusive_step`]; `hir_analyses::trip_count` alone
    /// concludes it, beside [`Self::trip_count`].
    pub fn set_inclusive_step(&mut self, inclusive_step: InclusiveStep) {
        self.inclusive_step = inclusive_step;
    }

    /// Stamp [`Self::role`]; `hir_passes::loops::auto_vectorize` alone
    /// concludes it, on the loops it emits.
    pub fn set_role(&mut self, role: LoopRole) {
        self.role = role;
    }

    /// Stamp [`Self::unroll_directive`] from the heuristics; the one other
    /// writer, [`Self::refine_inherited_to_no_vectorize`], only tightens it.
    pub fn set_unroll_directive(&mut self, unroll_directive: LoopUnrollDirective) {
        self.unroll_directive = unroll_directive;
    }
}

impl HirForOfStmt {
    /// Stamp [`Self::has_outer_continue`]; `hir_analyses::loop_shape` alone
    /// concludes it.
    pub fn set_has_outer_continue(&mut self, has_outer_continue: bool) {
        self.has_outer_continue = has_outer_continue;
    }
}

impl HirIndexExpr {
    /// Record a bounds verdict on the access; see [`Stamped::concluded`] for
    /// what a verdict can change. Every elision system concludes through here,
    /// and the first proof that removes the guard is the one recorded.
    pub fn set_check(&mut self, verdict: Stamped<BoundsCheckPolicy>) {
        self.check = self.check.concluded(verdict);
    }

    /// Put back the guard the lowering-time length proof removed, once the loop
    /// end it was proven against is bound once; any other stamp is kept
    /// ([`Stamped::without_symbolic_length_proof`]).
    /// `hir_passes::loops::for_of_range_end` alone withdraws it.
    pub fn withdraw_symbolic_length_proof(&mut self) {
        self.check = self.check.without_symbolic_length_proof();
    }

    /// Stamp [`Self::len_source`] with what the declaring local proves;
    /// `hir_analyses::len_source` alone concludes it.
    ///
    /// Written whole, over what lowering derived from the receiver's type: a
    /// trusted count answers `Const`, a re-bound local `Header`, so the stamp
    /// also withdraws a type-derived constant the body no longer honours. The
    /// narrower writer, [`Self::fold_whole_program_len`], runs after it and
    /// refines a header only.
    pub fn set_len_source(&mut self, len_source: HirLenSource) {
        self.len_source = len_source;
    }

    /// Fold the element count every write to the receiver's field allocates
    /// into [`Self::len_source`]: a header read becomes the constant, and any
    /// other source is kept ([`HirLenSource::with_whole_program_count`]).
    /// `hir_analyses::field_len` alone calls it, after `hir_analyses::len_source`
    /// has completed the stamp it refines.
    pub fn fold_whole_program_len(&mut self, count: u64) {
        self.len_source = self.len_source.with_whole_program_count(count);
    }

    /// Stamp [`Self::idx_signedness`]; `hir_analyses::index_signedness` alone
    /// concludes it. The last write wins, and the pass restates the answer on
    /// every run.
    pub fn set_idx_signedness(&mut self, idx_signedness: IndexSignedness) {
        self.idx_signedness = idx_signedness;
    }

    /// Stamp [`Self::bytes`]; `hir_analyses::layout::access_bytes` alone
    /// concludes it, from the addressing chain, and restates it on every run.
    pub fn set_bytes(&mut self, bytes: AccessBytes) {
        self.bytes = bytes;
    }
}

impl HirArrayLen {
    /// Stamp [`Self::len_source`] with the constant or header a pass proved.
    pub fn set_len_source(&mut self, len_source: HirLenSource) {
        self.len_source = len_source;
    }
}

impl HirAllocation {
    /// Stamp [`Self::strategy`]; `hir_analyses::alloc_routing` alone concludes it.
    pub fn set_strategy(&mut self, strategy: HirAllocStrategy) {
        self.strategy = strategy;
    }
}

impl HirArenaAllocation {
    /// Stamp [`Self::strategy`]; `hir_analyses::alloc_routing` alone concludes it.
    pub fn set_strategy(&mut self, strategy: HirAllocStrategy) {
        self.strategy = strategy;
    }
}

impl HirNewArray {
    /// Stamp [`Self::strategy`]; `hir_analyses::alloc_routing` alone concludes it.
    pub fn set_strategy(&mut self, strategy: HirAllocStrategy) {
        self.strategy = strategy;
    }

    /// Seed the sign guard of [`Self::count_proof`];
    /// `hir_analyses::alloc_routing` concludes it from the count's shape, and
    /// [`HirExprKind::set_array_count_proof`] is the door for what a later
    /// analysis proves about it.
    ///
    /// The allocation is built with the guard (the proof's default), and this
    /// seed concludes through [`ArrayCountProof::concluded_by`] like every other
    /// write: it can discharge the guard, never put it back.
    pub fn set_count_check(&mut self, check: ArrayCountCheck) {
        let seed = ArrayCountProof {
            check,
            ceiling: CountCeiling::Unproven,
        };
        *self.count_proof = self.count_proof.concluded_by(seed);
    }
}

impl HirExprKind {
    /// Stamp the strategy an array form carries inline (`ArrayRepeat`,
    /// `HeapArrayInit`, `ArrayConcat`); any other expression is refused, its
    /// payload struct having its own `set_strategy`.
    /// `hir_analyses::alloc_routing` alone concludes it.
    #[must_use = "a refused write leaves the form on its default strategy"]
    pub fn set_array_form_strategy(&mut self, routed: HirAllocStrategy) -> ArrayFormWrite {
        let (Self::ArrayRepeat { strategy, .. }
        | Self::HeapArrayInit { strategy, .. }
        | Self::ArrayConcat { strategy, .. }) = self
        else {
            return ArrayFormWrite::NotThisForm;
        };
        *strategy = routed;
        ArrayFormWrite::Written
    }

    /// The strategy an array allocation was routed to — a `new T[n]`'s, or the
    /// one an array form carries inline — or `None` for any other expression.
    pub fn array_strategy(&self) -> Option<HirAllocStrategy> {
        if let Self::NewArray(array) = self {
            return Some(array.strategy);
        }

        if let Self::ArrayRepeat { strategy, .. }
        | Self::HeapArrayInit { strategy, .. }
        | Self::ArrayConcat { strategy, .. } = self
        {
            return Some(*strategy);
        }
        None
    }

    /// Stamp the byte an `ArrayRepeat` fills with; any other expression is
    /// refused. `hir_analyses::alloc_routing` alone concludes it.
    #[must_use = "a refused write leaves the form without its fill byte"]
    pub fn set_array_repeat_fill_byte(&mut self, replicated_byte: Option<u8>) -> ArrayFormWrite {
        let Self::ArrayRepeat { fill_byte, .. } = self else {
            return ArrayFormWrite::NotThisForm;
        };
        *fill_byte = replicated_byte;
        ArrayFormWrite::Written
    }

    /// Stamp what an `ArrayRepeat`'s buffer holds on return; any other
    /// expression is refused. `hir_analyses::alloc_routing` alone concludes it.
    #[must_use = "a refused write leaves the form on its conservative data state"]
    pub fn set_array_repeat_data_init(&mut self, held_on_return: DataInit) -> ArrayFormWrite {
        let Self::ArrayRepeat { data_init, .. } = self else {
            return ArrayFormWrite::NotThisForm;
        };
        *data_init = held_on_return;
        ArrayFormWrite::Written
    }
}

impl HirProgram {
    /// Record that the analysis owning `bit` has run: the one write door of the
    /// [`AnalysesRun`] mask, named at each call as `|ran| &mut ran.<analysis>`.
    pub fn mark_analysis_ran(&mut self, bit: fn(&mut AnalysesRun) -> &mut bool) {
        *bit(&mut self.analyses_run) = true;
    }

    /// Stamp [`Self::uses_hash_key`]; `hir_analyses::hash_key_usage` alone
    /// concludes it.
    pub fn set_uses_hash_key(&mut self, uses_hash_key: bool) {
        self.uses_hash_key = uses_hash_key;
    }
}

impl HirLValue {
    /// Record a bounds verdict on an index target; a no-op for any other target,
    /// which carries none. The lvalue twin of [`HirIndexExpr::set_check`].
    pub fn set_index_check(&mut self, verdict: Stamped<BoundsCheckPolicy>) {
        if let Self::Index { check, .. } = self {
            *check = check.concluded(verdict);
        }
    }

    /// The lvalue twin of [`HirIndexExpr::withdraw_symbolic_length_proof`]; a
    /// no-op for any target other than an index.
    pub fn withdraw_index_symbolic_length_proof(&mut self) {
        if let Self::Index { check, .. } = self {
            *check = check.without_symbolic_length_proof();
        }
    }

    /// Stamp the `len_source` of an index target; a no-op for any other target,
    /// which carries none. The lvalue twin of [`HirIndexExpr::set_len_source`],
    /// under the same rule; `hir_analyses::len_source` alone concludes it.
    pub fn set_index_len_source(&mut self, found: HirLenSource) {
        if let Self::Index { len_source, .. } = self {
            *len_source = found;
        }
    }

    /// The lvalue twin of [`HirIndexExpr::fold_whole_program_len`]; a no-op for
    /// any target other than an index.
    pub fn fold_index_whole_program_len(&mut self, count: u64) {
        if let Self::Index { len_source, .. } = self {
            *len_source = len_source.with_whole_program_count(count);
        }
    }

    /// Stamp the `bytes` of a field target; a no-op for any other target. The
    /// lvalue twin of `HirFieldExpr::set_bytes`.
    pub fn set_field_bytes(&mut self, found: AccessBytes) {
        if let Self::Field { bytes, .. } = self {
            *bytes = found;
        }
    }

    /// Stamp the `bytes` of an index target; a no-op for any other target. The
    /// lvalue twin of [`HirIndexExpr::set_bytes`].
    pub fn set_index_bytes(&mut self, found: AccessBytes) {
        if let Self::Index { bytes, .. } = self {
            *bytes = found;
        }
    }

    /// Stamp the `idx_signedness` of an index target; a no-op for any other
    /// target, which carries none. The lvalue twin of
    /// [`HirIndexExpr::set_idx_signedness`], so one fact has one door on both
    /// shapes; `hir_analyses::index_signedness` alone concludes it.
    pub fn set_index_idx_signedness(&mut self, found: IndexSignedness) {
        if let Self::Index { idx_signedness, .. } = self {
            *idx_signedness = found;
        }
    }
}
#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirExpr;

    const FOLDED_COUNT: u64 = 8;

    fn operand() -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        ))
    }

    fn access(len_source: HirLenSource) -> HirIndexExpr {
        HirIndexExpr {
            receiver: operand(),
            idx: operand(),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::default(),
            len_source,
            bytes: AccessBytes::default(),
        }
    }

    fn index_target(len_source: HirLenSource) -> HirLValue {
        HirLValue::Index {
            receiver: operand(),
            idx: operand(),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::default(),
            len_source,
            bytes: AccessBytes::default(),
        }
    }

    fn len_source_of(target: &HirLValue) -> Option<HirLenSource> {
        match target {
            HirLValue::Index { len_source, .. } => Some(*len_source),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        }
    }

    /// Reddens when the field fold overwrites a constant another proof
    /// established, or hands a bare pointer a length.
    #[test]
    fn test_fold_whole_program_len_refines_a_header_and_keeps_every_other_source() {
        let mut header = access(HirLenSource::Header);
        header.fold_whole_program_len(FOLDED_COUNT);
        assert_eq!(header.len_source, HirLenSource::Const(FOLDED_COUNT));

        let mut declared = access(HirLenSource::Const(2));
        declared.fold_whole_program_len(FOLDED_COUNT);
        assert_eq!(declared.len_source, HirLenSource::Const(2));

        let mut bare = access(HirLenSource::Unknown);
        bare.fold_whole_program_len(FOLDED_COUNT);
        assert_eq!(bare.len_source, HirLenSource::Unknown);
    }

    /// The completion restates what the declaring local proves, so it may
    /// withdraw a constant lowering took from the type: a re-bound local is a
    /// header read again.
    #[test]
    fn test_set_len_source_completion_overwrites_a_type_derived_constant() {
        let mut rebound = access(HirLenSource::Const(4));
        rebound.set_len_source(HirLenSource::Header);
        assert_eq!(rebound.len_source, HirLenSource::Header);
    }

    #[test]
    fn test_index_target_len_source_doors_follow_the_node_rule() {
        let mut target = index_target(HirLenSource::Header);
        let folded = Some(HirLenSource::Const(FOLDED_COUNT));
        target.fold_index_whole_program_len(FOLDED_COUNT);
        assert_eq!(len_source_of(&target), folded);
        target.fold_index_whole_program_len(FOLDED_COUNT + 1);
        assert_eq!(len_source_of(&target), folded);
        target.set_index_len_source(HirLenSource::Header);
        assert_eq!(len_source_of(&target), Some(HirLenSource::Header));
    }

    /// A door of another form is a no-op, not a panic.
    #[test]
    fn test_index_target_doors_ignore_a_target_without_the_stamp() {
        let mut target = HirLValue::Local(LocalId::new(0));
        target.fold_index_whole_program_len(FOLDED_COUNT);
        target.set_index_bytes(AccessBytes::Reinterpreted);
        assert_eq!(len_source_of(&target), None);
    }

    #[test]
    fn test_set_bytes_records_the_verdict_on_both_access_shapes() {
        let mut node = access(HirLenSource::Header);
        node.set_bytes(AccessBytes::Reinterpreted);
        assert_eq!(node.bytes, AccessBytes::Reinterpreted);

        let mut target = index_target(HirLenSource::Header);
        target.set_index_bytes(AccessBytes::Reinterpreted);
        let HirLValue::Index { bytes, .. } = target else {
            panic!("the fixture is an index target");
        };
        assert_eq!(bytes, AccessBytes::Reinterpreted);
    }

    #[test]
    fn test_array_form_doors_refuse_a_form_they_do_not_write() {
        let mut other = HirExprKind::IntLiteral(0);
        assert_eq!(
            other.set_array_form_strategy(HirAllocStrategy::LibcMalloc),
            ArrayFormWrite::NotThisForm
        );
        assert_eq!(
            other.set_array_repeat_fill_byte(Some(0)),
            ArrayFormWrite::NotThisForm
        );
        assert_eq!(
            other.set_array_repeat_data_init(DataInit::Unzeroed),
            ArrayFormWrite::NotThisForm
        );
    }
}
