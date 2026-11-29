//! The analyses table — the ordered list of read-only stamps.
//!
//! The *policy* half of the analyses phase: which analyses run, in which order,
//! and which `analyses_run` bit each flips. The *mechanism* (run in order, time
//! each, fire `on_ran`, validate order) is
//! [`axle_sema_kernel::pass::Pipeline`].
//!
//! Order is load-bearing and authored here as data. The `requires` column names
//! the real intra-phase data dependencies;
//! [`Pipeline::try_new`](axle_sema_kernel::pass::Pipeline::try_new) rejects a
//! violated order in every build profile. A dependency on a pass outside this
//! phase (`alloc_routing` reading the `unzeroed_alloc` transform) is honoured by
//! phase ordering in `orchestrate`, not expressible here.
//!
//! Most rows derive facts and destroy none, so their invalidation set is empty
//! by construction ([`StampPass`]). The six that **rewrite** (`realloc_idiom`,
//! `fault_lower`, `accessor_coalesce`, `narrowing_roundtrip`, `mersenne_modulo`, `trait_box_synth`) declare theirs ([`RewritePass`]) —
//! "destroys nothing, and here is why" is a different statement from "nobody
//! looked".

use axle_hir::HirProgram;

use axle_sema_kernel::error::KernelError;
use axle_sema_kernel::pass::{
    always, no_hook, OrderSpec, PassTier, Pipeline, PipelineEntry, RewritePass, StampPass,
};

use super::schedule_bounds::{bounds_rows, fault_rows};
use super::schedule_row::{analysis, optional, rewrite, AnalysesCtx, Row};
use super::*;
use crate::hir_passes::idioms::realloc_idiom;
use crate::hir_passes::numeric::mersenne_modulo;
use crate::pass::facts::{self, FactSet};

/// Build the analyses table.
///
/// A row without `flips` either owes no bit (its absent stamp is already the
/// conservative answer) or raises its own from inside its body, because the bit
/// says something the schedule cannot see (`accessor_shape`, `class_invariants`).
pub(super) fn analyses_table() -> Result<Pipeline<HirProgram, (), AnalysesCtx, FactSet>, KernelError>
{
    let mut rows: Vec<Row> = vec![
        // Dense ranks for the exception classes: what a raise set indexes.
        analysis!("error_numbering", error_numbering::run, flips = error_ranks),
        // Which classes can leave which function.
        analysis!(
            "may_throw",
            may_throw::compute,
            requires = &["error_numbering"],
            flips = may_throw
        ),
        // Tail-call sites — read by codegen's `tail` qualifier.
        analysis!("tail_call", tail_call::compute, flips = tail_call),
        // Projects both sets above onto each `Call`'s `effect`.
        analysis!(
            "call_effects",
            call_effects::run,
            requires = &["tail_call", "may_throw"],
            flips = call_effects
        ),
        // Per-fn purity classification — drives `memory(none)`.
        analysis!("purity", purity::run, flips = purity),
        // Per-fn termination — drives `mustprogress`; `will_return` gates callees
        // and is never LLVM's `willreturn`, which a trap-ending path would violate.
        analysis!("termination", termination::compute, flips = termination),
        // Per-fn "always throws" — drives the LLVM `cold` attribute.
        analysis!("cold_fn", cold_fn::run, flips = cold_fn),
        // Per-fn arena usage — drives `emit_arena_reset_if_used`.
        analysis!("arena_usage", arena_usage::compute, flips = arena_usage),
        // Call-graph `nofree`. Optional: it only adds a `nofree`. Requires
        // `arena_usage` for correctness — a missed arena reset is a UAF.
        optional(analysis!(
            "nofree",
            nofree::run,
            requires = &["purity", "arena_usage"]
        )),
        // Per-ctor "all fields initialised" — read by the pre-ctor memset skip.
        // Requires `may_throw` for correctness: an unwind double-free otherwise.
        analysis!(
            "ctor_init",
            ctor_init::run,
            requires = &["may_throw"],
            flips = ctor_init
        ),
        // Per-type "needs pre-ctor memset". Reads `ctor_inits_all`.
        analysis!(
            "zero_init",
            zero_init::run,
            requires = &["ctor_init"],
            flips = zero_init
        ),
        // Per-loop outer-continue shape — read by codegen's update-block choice.
        analysis!("loop_shape", loop_shape::run, flips = loop_shape),
        // Per-allocation tier (`HirAllocStrategy`); `unzeroed_alloc` ran in an
        // earlier phase.
        analysis!("alloc_routing", alloc_routing::run, flips = alloc_routing),
        // Per-loop arena-scope classification.
        analysis!(
            "loop_arena_scope",
            loop_arena_scope::compute,
            flips = loop_arena_scope
        ),
        // Per-loop trip-count bound — read by codegen's `!prof` weight and by
        // `loop_unroll` below. Mandatory: `loop_unroll` is a `Lower` pass that
        // reads this stamp, and a `Lower` pass may not depend on an `Optimise`
        // one.
        analysis!("trip_count", trip_count::run),
        // Per-loop unroll/vectorize directive. Reads the trip count above.
        analysis!(
            "loop_unroll",
            loop_unroll::run,
            requires = &["trip_count"],
            flips = loop_unroll
        ),
        // Index length source from the local's const buffer count. Mandatory:
        // unstamped, codegen emits no bounds guard at all —
        // `tests/samples/compile_pass/optimize/frontier/bounds_empty_array_index_zero_traps.axle`.
        analysis!("len_source", len_source::run),
        // `Const(n)` length for a field every write fills alike; else `Header`.
        optional(analysis!("field_len", field_len::run)),
        // Signedness of index / range expressions.
        analysis!(
            "index_signedness",
            index_signedness::run,
            flips = index_signedness
        ),
        // Signedness of every scalar op. Mandatory: the `Signed` default is the
        // wrong instruction for an unsigned operand, in well-formed IR.
        analysis!("scalar_signedness", scalar_signedness::run),
    ];
    rows.extend(bounds_rows());
    rows.extend(vec![
        // Template-body flag, before every reader: only this pass clears the
        // template's `true` on an instantiated method.
        analysis!("template_body", template_body::run, flips = template_body),
        // Folds allocation / copy / free into one `realloc`. Requires
        // `template_body` for correctness. Destroys nothing: the free it folds is
        // the one `drop_insertion` emitted for that allocation.
        rewrite!(
            "realloc_idiom",
            realloc_idiom::run,
            destroys = FactSet::NONE,
            requires = &["alloc_routing", "template_body"],
            flips = realloc_idiom
        ),
    ]);
    rows.extend(fault_rows());
    rows.extend(vec![
        // Div guard elision for a variable divisor `range` proved `>= 1`. Folds into
        // the plan the `div_guard` transform row wrote, which ran in an earlier
        // phase and so cannot be named in a `requires`; the whole-pipeline order
        // test pins that position.
        optional(analysis!(
            "positive_range",
            positive_range::run,
            requires = &["range"]
        )),
        // Magic-multiply for a loop-invariant divisor; a profitability gate only.
        optional(analysis!(
            "loop_invariant_divisor",
            loop_invariant_divisor::run
        )),
        // Effective return type (`void main` → `i32 main`).
        analysis!(
            "main_signature",
            main_signature::run,
            flips = main_signature
        ),
        // Per-fn implicit-tail-return shape. Reads `effective_return_type`.
        analysis!(
            "tail_expr",
            tail_expr::run,
            requires = &["main_signature"],
            flips = tail_expr
        ),
        // Per-parameter LLVM-ABI attribute summary.
        analysis!(
            "param_abi_attrs",
            param_abi_attrs::run,
            flips = param_abi_attrs
        ),
        // Per-parameter `readonly` / `nocapture`; after `param_abi_attrs`, whose
        // rebuild would clobber them.
        analysis!(
            "param_ref_attrs",
            param_ref_attrs::run,
            requires = &["param_abi_attrs"],
            flips = param_ref_attrs
        ),
        // Per-field-load ABI attribute summary.
        analysis!(
            "load_abi_attrs",
            load_abi_attrs::run,
            flips = load_abi_attrs
        ),
        // Per-function `alwaysinline` decision.
        analysis!(
            "inline_decision",
            inline_decision::run,
            flips = inline_decision
        ),
        // Inheritance closure — read by `catch` matching and `x is C`.
        analysis!(
            "subclass_closure",
            subclass_closure::run,
            flips = subclass_closure
        ),
        // Per-`(trait, class)` dispatch row.
        analysis!(
            "trait_dispatch_rows",
            trait_dispatch_rows::run,
            flips = trait_dispatch_rows
        ),
        // Per-class "crosses a `spawn`" — read by codegen's refcount atomicity;
        // unrun, every class stays atomic.
        optional(analysis!(
            "thread_locality",
            thread_locality::run,
            requires = &["trait_dispatch_rows"]
        )),
        // Primitive→trait coercion boxes, extending the rebuilt dispatch table.
        // Destroys nothing: no derived fact reads the table's prior content.
        rewrite!(
            "trait_box_synth",
            trait_box_synth::run,
            destroys = FactSet::NONE,
            requires = &["trait_dispatch_rows"]
        ),
        // Per-trait implementer tags — read by `x is Trait`; needs the final table.
        analysis!(
            "trait_impl_closure",
            trait_impl_closure::run,
            requires = &["trait_box_synth"],
            flips = trait_impl_closure
        ),
        // Classes that may drop the RTTI header; a negative set, so unrun keeps
        // every header.
        analysis!(
            "rtti_layout",
            rtti_layout::run,
            requires = &["trait_impl_closure"],
            flips = rtti_layout
        ),
        // Class fields stored inline in their parent; absent means a pointer.
        rewrite!(
            "field_inline",
            field_inline::run,
            destroys = FactSet::NONE,
            requires = &["rtti_layout"],
            flips = field_inline
        ),
        // Field permutation by alignment, reading the inlined widths; absent
        // means identity.
        analysis!(
            "field_layout",
            field_layout::run,
            requires = &["field_inline"],
            flips = field_layout
        ),
        // "Creates no `Weak<T>`" — read by the last-strong drop.
        analysis!(
            "shared_weak_usage",
            shared_weak_usage::run,
            flips = shared_weak_usage
        ),
        // The write summary again, a trait call followed into every body its
        // rows can run, on the bodies the hoist below reads.
        optional(analysis!(
            "callee_writes_final",
            callee_writes::after_dispatch,
            requires = &[
                "purity",
                "arena_usage",
                "nofree",
                "template_body",
                "trait_box_synth",
                "field_inline"
            ]
        )),
        // One preheader precheck for a counted loop's guard; after
        // `template_body`, so templates are skipped, and reads the access's
        // stamped `HirLenSource`. A callee is admitted on its write summary, the
        // final exception set and the termination proof, so all three are read
        // after they settle. A trait call is admitted on the bodies of its
        // dispatch rows.
        optional(analysis!(
            "loop_bounds_hoist",
            loop_bounds_hoist::run,
            requires = &[
                "template_body",
                "len_source",
                "termination",
                "may_throw_post_fault",
                "trait_dispatch_rows",
                "callee_writes_final"
            ]
        )),
        // Faithful-libm intrinsic stamp; order-independent.
        analysis!(
            "intrinsic_lowering",
            intrinsic_lowering::run,
            flips = intrinsic_lowering
        ),
        // Stdlib atomic-cell method stamp; order-independent.
        analysis!(
            "atomic_lowering",
            atomic_lowering::run,
            flips = atomic_lowering
        ),
        // A join's element release — `Lower`: codegen's collector descriptor
        // reads it, and unstamped leaks on cancel.
        analysis!("join_release", join_release::run),
        // A `Thread` entry's value release — `Lower`: the worker thunk reads it,
        // and unstamped leaks every owned result.
        analysis!("thread_result_release", thread_result_release::run),
        // What a raising constructor's allocation releases of its block —
        // `Lower`: the `new` lowering and the `spawn new` thunk read it, and
        // unstamped leaks the block on every raised edge.
        analysis!("abandoned_release", abandoned_release::run),
        // Indirectly referenced functions — read by codegen's `fastcc` choice.
        analysis!(
            "address_taken",
            address_taken::run,
            requires = &["trait_dispatch_rows"],
            flips = address_taken
        ),
        // Which functions may take `fastcc` — `Lower`: the declaration and every
        // direct call read it, and unstamped is the C convention on both sides.
        analysis!(
            "call_convention",
            call_convention::run,
            requires = &["address_taken"]
        ),
        // Which signatures may carry the failure transport — `Lower`: the
        // declaration and every call site read it, and unstamped is the plain
        // signature on both sides. The post-fault refresh of the exception
        // sets is optional, so it cannot be a `requires`: the rewrites before
        // it replace a call with its callee's unchecked happy path, so it only
        // removes raises, and a set read before it admits a transport a
        // function no longer needs, on both sides of every call alike.
        analysis!(
            "failure_record",
            failure_record::run,
            requires = &["may_throw", "address_taken"]
        ),
        // What a return may claim about its pointer — `Lower`: the declaration
        // reads it, and unstamped is no claim. After `trait_box_synth`, whose
        // shims it covers, and on the exception sets: a function `may_throw`
        // has not stamped reads as one that cannot raise, and would claim a
        // value its unwind edge leaves undefined. A set read before the
        // optional post-fault refresh, which only removes raises, claims less,
        // never more.
        analysis!(
            "return_pointer_claim",
            return_pointer_claim::run,
            requires = &["main_signature", "trait_box_synth", "may_throw"]
        ),
        // Parameter non-negativity from every visible call site's interval.
        optional(analysis!(
            "nonneg_params",
            nonneg_params::run,
            requires = &["range", "address_taken"]
        )),
        // `NoVectorize` on a counting `while` its guard intervals bound under the
        // vector floor. Unrun leaves the directive `loop_unroll` chose — the back
        // end's default.
        optional(analysis!(
            "short_trip",
            short_trip::run,
            requires = &["loop_unroll", "nonneg_params"]
        )),
        // Tags a loop-resident `if` that chooses between two cheap values by
        // comparing two loaded values — read by codegen's `!unpredictable`. After
        // the rewriters so it sees the final conditions; unrun leaves no tag.
        optional(analysis!(
            "unpredictable_branch",
            unpredictable_branch::run,
            requires = &["accessor_coalesce", "narrowing_roundtrip"]
        )),
        // Drops an allocation's `count < 0` guard on a count proven non-negative.
        optional(analysis!(
            "array_count_check_downgrade",
            array_count_check_downgrade::run,
            requires = &["nonneg_params", "alloc_routing"]
        )),
        // Withholds an `llvm.assume` the callee cannot use; unrun keeps them all.
        optional(analysis!(
            "assume_utility",
            assume_utility::run,
            requires = &["range", "nonneg_params"]
        )),
        // `x % (2^k - 1)` on a dividend `range` bounded inside `[0, 2^(2k) - 2]`
        // becomes a mask, a shift and one conditional subtract. After
        // `assume_utility`, the last reader of `range`'s intervals: the folded
        // shape carries none. Destroys nothing: a node is replaced by an
        // equal-valued tree and no storage moves. Skipped at the floor, where the
        // remainder is the conservative answer.
        optional(rewrite!(
            "mersenne_modulo",
            mersenne_modulo::run,
            destroys = FactSet::NONE,
            requires = &["range", "assume_utility"]
        )),
        // Per-access byte-meaning verdict — read by codegen's alias tag, range
        // and alignment; a missed node keeps `Reinterpreted`, which states nothing.
        // After `alloc_routing`: a raw pointer's alignment proof reads the final
        // allocation tier of the buffer it was derived from.
        analysis!(
            "access_bytes",
            access_bytes::run,
            requires = &["alloc_routing"]
        ),
        // Whether a field read addresses its receiver where it sits — read by
        // codegen's field read; a missed node keeps `Value`, which loads the
        // receiver whole and is correct for any receiver. Late, beside
        // `access_bytes`, so it sees the final field chains.
        analysis!("field_receiver", field_receiver::run),
        // A `synchronized` block whose monitor nothing can contend for — read by
        // codegen's `synchronized` lowering, which then emits no lock at all.
        // Unrun keeps every lock, which is the conservative direction and why
        // the row owes no bit.
        optional(analysis!("monitor_exclusion", monitor_exclusion::run)),
        // "A `hash_key` call survives" — gates the seed draw. Last: it must see
        // the final bodies, or every hash is keyed with zero.
        analysis!(
            "hash_key_usage",
            hash_key_usage::run,
            flips = hash_key_usage
        ),
    ]);
    // Wired although every row's declared set is empty, so a rewriting row that
    // declares one is applied without touching the driver.
    Pipeline::try_new(rows, Box::new(facts::apply))
}

/// The order-relevant face of every analyses row, for the whole-pipeline order
/// check in [`crate::hir_builder::pipeline`].
///
/// # Errors
/// Whatever [`analyses_table`] refuses.
pub(crate) fn order_specs() -> Result<Vec<OrderSpec>, KernelError> {
    Ok(analyses_table()?.order_specs().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authored order — the exact analysis sequence codegen and the
    /// downstream stamps depend on. Pinned so an accidental reorder or a
    /// dropped row reddens here, not in a hard-to-trace miscompile.
    const EXPECTED_ORDER: &[&str] = &[
        "error_numbering",
        "may_throw",
        "tail_call",
        "call_effects",
        "purity",
        "termination",
        "cold_fn",
        "arena_usage",
        "nofree",
        "ctor_init",
        "zero_init",
        "loop_shape",
        "alloc_routing",
        "loop_arena_scope",
        "trip_count",
        "loop_unroll",
        "len_source",
        "field_len",
        "index_signedness",
        "scalar_signedness",
        "range",
        "bounds_dom",
        "bounds_redundancy",
        "template_body",
        "realloc_idiom",
        "callee_writes",
        "relational",
        "accessor_shape",
        "fault_lower",
        "accessor_coalesce",
        "narrowing_roundtrip",
        "may_throw_post_fault",
        "tail_call_post_fault",
        "call_effects_post_fault",
        "positive_range",
        "loop_invariant_divisor",
        "main_signature",
        "tail_expr",
        "param_abi_attrs",
        "param_ref_attrs",
        "load_abi_attrs",
        "inline_decision",
        "subclass_closure",
        "trait_dispatch_rows",
        "thread_locality",
        "trait_box_synth",
        "trait_impl_closure",
        "rtti_layout",
        "field_inline",
        "field_layout",
        "shared_weak_usage",
        "callee_writes_final",
        "loop_bounds_hoist",
        "intrinsic_lowering",
        "atomic_lowering",
        "join_release",
        "thread_result_release",
        "abandoned_release",
        "address_taken",
        "call_convention",
        "failure_record",
        "return_pointer_claim",
        "nonneg_params",
        "short_trip",
        "unpredictable_branch",
        "array_count_check_downgrade",
        "assume_utility",
        "mersenne_modulo",
        "access_bytes",
        "field_receiver",
        "monitor_exclusion",
        "hash_key_usage",
    ];

    #[test]
    fn test_analyses_schedule_order_matches_expected_chain() {
        let table = analyses_table().expect("the authored analyses table is well-ordered");
        let labels: Vec<&str> = table.labels().collect();
        assert_eq!(labels, EXPECTED_ORDER);
    }

    #[test]
    fn test_analyses_schedule_requires_are_satisfied_by_order() {
        assert!(analyses_table().is_ok());
    }

    /// The rows that read a stamp another row concludes declare that row, so a
    /// reorder that puts the reader first is refused by `check_order` instead of
    /// reading the stamp's default: an empty exception set (cannot raise), a
    /// write summary of `Anything`.
    #[test]
    fn test_analyses_schedule_readers_require_the_stamps_they_read() {
        const READS: &[(&str, &str)] = &[
            ("failure_record", "may_throw"),
            ("return_pointer_claim", "may_throw"),
            ("call_effects_post_fault", "callee_writes"),
            ("call_effects_post_fault", "may_throw_post_fault"),
        ];
        let specs = order_specs().expect("the authored analyses table is well-ordered");
        for (reader, stamp) in READS {
            let spec = specs
                .iter()
                .find(|spec| spec.label == *reader)
                .expect("the reader is a row of the table");
            assert!(
                spec.requires.contains(stamp),
                "`{reader}` reads the `{stamp}` stamp and must require it"
            );
        }
    }
}
