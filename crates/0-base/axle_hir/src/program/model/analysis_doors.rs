//! Write doors (CONV-040) for the facts `hir_analyses` stamps on functions,
//! locals, loops, accesses and allocations.
//!
//! Each field stays `pub` so `..Default::default()` literals keep compiling;
//! the door is what names its writer: `git grep set_<fact>` lists every pass
//! that concludes it. A door states no rule beyond the assignment, the
//! protocol between writers (when there is more than one) lives on the door
//! that owns it.

use std::collections::HashSet;

use axle_sema_kernel::ownership::decide::{ResultAlias, Retention, UnwindOwner};

use crate::program::{AnalysesRun, ArrayCountProof, CountCeiling, DataInit};
use crate::stmt::LoopUnrollDirective;
use crate::{
    ArrayCountCheck, BoundsCheckPolicy, BulkBounds, CallConvention, FailureRecord,
    HirAllocStrategy, HirAllocation, HirArenaAllocation, HirArrayLen, HirExprKind, HirForOfStmt,
    HirFunction, HirIndexExpr, HirLValue, HirLenSource, HirLocal, HirLoopMeta, HirNewArray,
    HirProgram, HirTripCount, InclusiveStep, IndexSignedness, InlineHint, IntrinsicLowering,
    LocalId, Stamped,
};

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

    /// Stamp [`Self::call_convention`]; `hir_analyses::call_convention` alone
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

    /// Stamp [`Self::trip_count`]; `hir_analyses::trip_count` alone concludes it.
    pub fn set_trip_count(&mut self, trip_count: HirTripCount) {
        self.trip_count = trip_count;
    }

    /// Stamp [`Self::inclusive_step`]; `hir_analyses::trip_count` alone
    /// concludes it, beside [`Self::trip_count`].
    pub fn set_inclusive_step(&mut self, inclusive_step: InclusiveStep) {
        self.inclusive_step = inclusive_step;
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

    /// Stamp [`Self::len_source`]; `hir_analyses::len_source` completes it.
    pub fn set_len_source(&mut self, len_source: HirLenSource) {
        self.len_source = len_source;
    }

    /// Stamp [`Self::idx_signedness`]; `hir_analyses::index_signedness` alone
    /// concludes it.
    pub fn set_idx_signedness(&mut self, idx_signedness: IndexSignedness) {
        self.idx_signedness = idx_signedness;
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
    /// `HeapArrayInit`, `ArrayConcat`); a no-op for every other expression, whose
    /// payload struct has its own `set_strategy`. `hir_analyses::alloc_routing`
    /// alone concludes it.
    pub fn set_array_form_strategy(&mut self, found: HirAllocStrategy) {
        if let Self::ArrayRepeat { strategy, .. }
        | Self::HeapArrayInit { strategy, .. }
        | Self::ArrayConcat { strategy, .. } = self
        {
            *strategy = found;
        }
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

    /// Stamp the byte an `ArrayRepeat` fills with; a no-op for every other
    /// expression. `hir_analyses::alloc_routing` alone concludes it.
    pub fn set_array_repeat_fill_byte(&mut self, found: Option<u8>) {
        if let Self::ArrayRepeat { fill_byte, .. } = self {
            *fill_byte = found;
        }
    }

    /// Stamp what an `ArrayRepeat`'s buffer holds on return; a no-op for every
    /// other expression. `hir_analyses::alloc_routing` alone concludes it.
    pub fn set_array_repeat_data_init(&mut self, found: DataInit) {
        if let Self::ArrayRepeat { data_init, .. } = self {
            *data_init = found;
        }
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

    /// Stamp the `len_source` of an index target; a no-op for any other target,
    /// which carries none. `hir_analyses::len_source` completes it.
    pub fn set_index_len_source(&mut self, found: HirLenSource) {
        if let Self::Index { len_source, .. } = self {
            *len_source = found;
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

impl BulkBounds {
    /// Stamp the destination length source of a checked bulk copy; a no-op for
    /// a proven one, which reads no length.
    pub fn set_dst_len(&mut self, found: HirLenSource) {
        if let Self::Checked { dst_len, .. } = self {
            *dst_len = found;
        }
    }

    /// Stamp the source length source of a checked bulk copy; a no-op for a
    /// proven one.
    pub fn set_src_len(&mut self, found: HirLenSource) {
        if let Self::Checked { src_len, .. } = self {
            *src_len = found;
        }
    }
}
