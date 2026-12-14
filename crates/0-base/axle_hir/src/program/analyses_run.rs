//! Per-analysis "has-run" bitmask carried on [`crate::program::HirProgram`].
//!
//! One bit per sema analysis, **declared once**: [`analyses_run!`] emits the
//! struct *and* `HirProgram::assert_analyses_ran` from the same list, so a bit
//! added to one is checked by the other. A hand-written assert list drifts — a
//! bit can be added, flipped by its row, and never read back, with nothing red.
//!
//! A bit says "the analysis that writes this fact has run". Codegen reads the
//! fact; the bit is what a debug build consults when the fact is absent, to tell
//! a pass that legitimately declined from a pass that never ran.

/// Declare the bitmask and its debug assertion from one list.
///
/// Two groups, because a false bit means two different things. `required` holds
/// the bits whose row is mandatory: sema always flips them, so a false one is an
/// analysis that was left out. `optional` holds the bits whose row is the
/// `optional` marker's — the `-O0` floor skips them on purpose, so a false bit is
/// a configuration, and asserting it would make the floor unbuildable.
///
/// An entry may carry a message in place of the default
/// `analysis::<name> did not run`, for a bit whose false value is something else
/// and would be misdescribed by that wording.
macro_rules! analyses_run {
    (@msg $field:ident $msg:literal) => { $msg };
    (@msg $field:ident) => {
        concat!("analysis::", stringify!($field), " did not run")
    };
    (
        required {
            $( $(#[$rdoc:meta])* $rfield:ident $(: $rmsg:literal)? ),* $(,)?
        }
        optional {
            $( $(#[$odoc:meta])* $ofield:ident ),* $(,)?
        }
    ) => {
        #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
        pub struct AnalysesRun {
            $( $(#[$rdoc])* pub $rfield: bool, )*
            $( $(#[$odoc])* pub $ofield: bool, )*
        }

        impl $crate::program::HirProgram {
            /// Panic when a mandatory analysis left its bit clear on a program
            /// that reached the end of sema.
            ///
            /// The absent stamp is not the conservative answer for most of these
            /// — it is a silently wrong one — which is why the bits exist at all
            /// and why the list is generated from the fields rather than kept
            /// beside them by hand.
            pub fn assert_analyses_ran(&self) {
                let r = &self.analyses_run;
                $( assert!(r.$rfield, analyses_run!(@msg $rfield $($rmsg)?)); )*
            }
        }
    };
}

analyses_run! {
    required {
        may_throw,
        error_ranks,
        tail_call,
        call_effects,
        purity,
        termination,
        cold_fn,
        arena_usage,
        returns_owned_string,
        ffi_string_ownership,
        ctor_init,
        zero_init,
        loop_shape,
        alloc_routing,
        loop_arena_scope,
        loop_unroll,
        index_signedness,
        main_signature,
        tail_expr,
        param_abi_attrs,
        param_ref_attrs,
        load_abi_attrs,
        inline_decision,
        subclass_closure,
        trait_dispatch_rows,
        trait_impl_closure,
        rtti_layout,
        field_layout,
        field_inline,
        shared_weak_usage,
        template_body,
        intrinsic_lowering,
        atomic_lowering,
        address_taken,
        /// The malloc / copy / free idiom has been folded into stamped
        /// [`crate::expr::HirNewArray::supersedes`] allocations. A consumer that
        /// emits an allocation must honour the field once this is set — the copy
        /// and the free that carried the old contents are gone.
        realloc_idiom,
        /// [`super::HirProgram::uses_hash_key`] reflects the final HIR. The
        /// bit is load-bearing because the flag's unset default is the *unsafe*
        /// direction: codegen skips the process-random seed draw and every hash
        /// runs against a key of zero (HashDoS-exposed), with no diagnostic
        /// anywhere.
        hash_key_usage,
        /// The escape stamp has been written: every allocation and closure
        /// carries [`axle_hir_core::verdict::AllocEscape::Escapes`] or
        /// [`axle_hir_core::verdict::AllocEscape::Confined`], and none is left `Unproven`.
        ///
        /// Read by `drop_insertion`, which decides from exactly that whether a
        /// `new T()` local owes a scope-exit release. The *shape* proves nothing:
        /// a confined allocation is a `HeapAlloc` too until the promotion
        /// rewrites it, and the promotion is optional. Neither reading of a bare
        /// survivor is correct — "escaped" leaks every confined allocation,
        /// "still owned" double-frees every escaping one — so `escape_analyse`
        /// is `PassTier::Lower`, no configuration may leave it out, and this bit
        /// is asserted.
        escape_analysis: "escape analysis did not run, so drop_insertion had no stamp to read — the pass is PassTier::Lower and no configuration may leave it out",
        /// The scope-exit cleanups on the program are the ones the current
        /// allocations call for.
        ///
        /// Unlike its neighbours this bit is not only *set* by the pass that
        /// derives it (`hir_passes::drop_insertion`) — it is **cleared** by any
        /// later pass that rewrites where a binding's storage lives, because the
        /// cleanup shape was chosen from the binding's type and its originating
        /// allocation. A pass that moves an allocation from the heap to the frame
        /// after the plan was drawn leaves a `free` aimed at a stack address,
        /// which is a crash rather than a lost optimisation.
        drop_plan: "the drop plan was invalidated after drop_insertion drew it and nothing recomputed it — a pass that rewrites where a binding's storage lives must run before the plan is drawn, not after",
    }
    optional {
        /// [`super::HirFunction::accessor`] is stamped and fresh. The stamp holds
        /// clones of body subtrees, so it is only valid between the pass that
        /// writes it and the consumer that reads it; this bit is what says so.
        accessor_shape,
        /// [`super::HirProgram::class_invariants`] is populated. Unlike the
        /// accessor stamp this does not go stale — an edge names field indices,
        /// which no pass renumbers — so the bit records only that the derivation
        /// ran.
        class_invariants,
        /// The template, arena and raise-set stamps of every function describe
        /// the bodies as they now stand, so a reader may take them without
        /// deriving them again.
        ///
        /// Cleared by every rewrite that does not declare that it keeps them, and by
        /// the table doors that add or replace a function; set only by
        /// `hir_analyses::effects::body_stamps`. A clear bit is the safe answer:
        /// the reader derives the stamps again.
        body_stamps,
    }
}
