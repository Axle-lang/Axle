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
//! phase (`alloc_routing` reading the `uninit_alloc` transform) is honoured by
//! phase ordering in `orchestrate`, not expressible here.
//!
//! Most rows derive facts and destroy none, so their invalidation set is empty
//! by construction ([`StampPass`]). The three that **rewrite** (`realloc_idiom`,
//! `fault_lower`, `trait_box_synth`) declare theirs ([`RewritePass`]) —
//! "destroys nothing, and here is why" is a different statement from "nobody
//! looked".

use axle_hir::HirProgram;

use axle_sema_kernel::error::KernelError;
use axle_sema_kernel::pass::{
    always, no_hook, OrderSpec, PassTier, Pipeline, PipelineEntry, RewritePass, StampPass,
};

use super::*;
use crate::hir_passes::idioms::realloc_idiom;
use crate::pass::facts::{self, FactSet};

/// What the analyses phase needs from the run: whether the optional rows run at
/// all. `-O0` clears it and every row marked `optional` is skipped.
pub(crate) struct AnalysesCtx {
    pub(crate) run_optional: bool,
}

/// The analyses table's row type: it derives onto the program and reports
/// nothing.
type Row = PipelineEntry<HirProgram, (), AnalysesCtx, FactSet>;

/// One analysis row: its label, its intra-phase `requires`, the compute entry
/// point, and the `analyses_run` bit it flips on completion.
///
/// Mandatory by default; a row opts out through [`optional`]. Forgetting the
/// marker costs a pass that runs when it need not, while a wrong `optional` is a
/// `-O0` that miscompiles.
macro_rules! analysis {
    ($label:literal, $run:path $(, requires = $req:expr)? $(, flips = $flip:ident)?) => {
        PipelineEntry {
            label: $label,
            tier: PassTier::Lower,
            requires: analysis!(@req $($req)?),
            provides: &[],
            forbids: &[],
            gate: always,
            pass: Box::new(StampPass::new($run)),
            on_ran: analysis!(@flip $($flip)?),
        }
    };
    (@req $req:expr) => { $req };
    (@req) => { &[] };
    (@flip $flip:ident) => { |p: &mut HirProgram| p.analyses_run.$flip = true };
    (@flip) => { no_hook };
}

/// A row that **rewrites** the HIR rather than only deriving onto it.
///
/// A rewrite cannot claim the [`StampPass`] adapter's "only ever adds", so it
/// declares its invalidation set instead.
macro_rules! rewrite {
    ($label:literal, $run:path, destroys = $facts:expr
     $(, requires = $req:expr)? $(, flips = $flip:ident)?) => {
        PipelineEntry {
            label: $label,
            tier: PassTier::Lower,
            requires: analysis!(@req $($req)?),
            provides: &[],
            forbids: &[],
            gate: always,
            pass: Box::new(RewritePass::new($run, $facts)),
            on_ran: analysis!(@flip $($flip)?),
        }
    };
}

/// Mark a row optional: `PassTier::Optimise`, and skipped at the floor.
///
/// A claim, not a convenience: the row asserts that skipping it still compiles
/// to correct code, because each stamp it would have written defaults to the
/// conservative answer — which is why its row below names that answer. Held by
/// two differential guards at the floor: identical diagnostics
/// (`axle_sema/tests/transform_independence.rs`) and identical runtime behaviour
/// (`axle_cli`'s `opt_floor_equivalence`).
///
/// A wrapper rather than a macro argument because `optional(analysis!(…))` reads
/// as what it is at the call site.
fn optional(row: Row) -> Row {
    Row {
        tier: PassTier::Optimise,
        gate: |c: &AnalysesCtx, _: &()| c.run_optional,
        ..row
    }
}

/// Build the analyses table.
///
/// A row carries `flips` when the schedule raises its bit through `on_ran` once
/// the pass returns. A row without it is one of two things, and its own comment
/// says which: either its absent stamp is already the conservative answer and no
/// bit is owed, or the pass raises its bit from inside its own body because the
/// bit says something the schedule cannot see (`accessor_shape` and
/// `class_invariants` are stamped that way). Grep the pass before concluding it
/// has no bit.
pub(super) fn analyses_table() -> Result<Pipeline<HirProgram, (), AnalysesCtx, FactSet>, KernelError>
{
    let rows: Vec<Row> = vec![
        // Which user functions can propagate an exception — drives codegen's
        // polling-skip optimisation.
        analysis!("may_throw", may_throw::compute, flips = may_throw),
        // Tail-call detector — codegen stamps the LLVM `tail` qualifier on the
        // sites this set holds.
        analysis!("tail_call", tail_call::compute, flips = tail_call),
        // Project the tail-call site set onto each `Call` node's
        // `effect.tail_position`.
        analysis!(
            "call_effects",
            call_effects::run,
            requires = &["tail_call", "may_throw"],
            flips = call_effects
        ),
        // Per-fn purity classification — drives `memory(none)`.
        analysis!("purity", purity::run, flips = purity),
        // Per-fn termination — drives `willreturn` / `mustprogress`.
        analysis!("termination", termination::compute, flips = termination),
        // Per-fn "always throws" — drives the LLVM `cold` attribute.
        analysis!("cold_fn", cold_fn::run, flips = cold_fn),
        // Per-fn arena usage — drives `emit_arena_reset_if_used`.
        analysis!("arena_usage", arena_usage::compute, flips = arena_usage),
        // Per-fn call-graph `nofree` — raises `no_free` on every user function
        // whose transitive callees never free. `arena_usage` is a *correctness*
        // `requires`: an unstamped `uses_arena` misses its arena-reset free, the
        // function is stamped `nofree`, and LLVM hoists a load across the reset
        // (UAF). The pass only adds a `nofree`, so an un-run pass leaves the strict
        // body-local classification untouched.
        optional(analysis!(
            "nofree",
            nofree::run,
            requires = &["purity", "arena_usage"]
        )),
        // Per-ctor "all fields initialised" — drives the skip-pre-ctor-memset
        // optimisation. (FFI-string ownership runs earlier, before async
        // lowering; see `orchestrate`.)
        //
        // `may_throw` is a *correctness* dependency: `ctor_inits_all` skips the
        // memset for a throw-free ctor, so a possibly-throwing ctor stamped first
        // would skip it and leak garbage into unwritten `Shared<T>` slots — an
        // unwind-path double-free. Encoded in `requires`.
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
        // Per-loop "body has outer-continue" classification — drives codegen's
        // increment-folded vs dedicated update-bb choice.
        analysis!("loop_shape", loop_shape::run, flips = loop_shape),
        // Per-allocation-site tier decision — stamps `HirAllocStrategy`. After
        // the `uninit_alloc` transform, so no intra-phase `requires`.
        analysis!("alloc_routing", alloc_routing::run, flips = alloc_routing),
        // Per-loop arena-scope classification.
        analysis!(
            "loop_arena_scope",
            loop_arena_scope::compute,
            flips = loop_arena_scope
        ),
        // Per-loop trip-count bound, read by codegen's back-edge `!prof` weight
        // and by `loop_unroll` below (which is why it runs first of the two: a
        // provably-tiny loop cannot repay a vector body). After the
        // `auto_vectorize` transform, so it sees the rewritten loop and tail.
        optional(analysis!("trip_count", trip_count::run)),
        // Per-loop unroll/vectorize directive. Reads the trip count above.
        analysis!("loop_unroll", loop_unroll::run, flips = loop_unroll),
        // Complete the index length-source stamp with the declaring local's const
        // buffer count — the second source of a length, which lowering cannot see
        // from the receiver type.
        //
        // **Mandatory**, and the absent stamp is *not* the conservative answer:
        // skipped, an access reaches codegen with no usable length source and
        // codegen emits **no bounds guard at all** —
        // `tests/samples/compile_pass/optimize/frontier/bounds_empty_array_index_zero_traps.axle`
        // reads slot 0 of a zero-length buffer and exits 0 instead of trapping.
        analysis!("len_source", len_source::run),
        // Drop `HirLocal::static_buf_count` on any rebind local. The count is
        // stamped from the declaring initialiser and nothing invalidates it, so a
        // re-bound local keeps the *first* buffer's count — larger than the real
        // length when the rebind shrank it, which un-guards an overrun. Runs after
        // `len_source` (which needs the counts) and before every reader of the
        // field. No `requires` on `len_source`: nothing here reads what that row
        // wrote, and the row order already states the order.
        analysis!("buf_count", buf_count::run),
        // Complete the length stamp for a **field**-rooted receiver that
        // `len_source` leaves at `Header`: a field every write fills with the same
        // compile-time count holds it for every instance, so the access reads
        // `Const(n)` and codegen compares against an integer instead of loading a
        // header. Placed after `len_source`, before every reader of the field.
        optional(analysis!("field_len", field_len::run)),
        // Per-expression signedness stamps on index / range exprs.
        analysis!(
            "index_signedness",
            index_signedness::run,
            flips = index_signedness
        ),
        // Per-scalar-op signedness stamp on arithmetic / comparison / cast nodes
        // (`sdiv`/`udiv`, `S*`/`U*`, `sext`/`zext`, `sitofp`/`uitofp`).
        //
        // **Mandatory**: the `Signed` default is the right answer for a signed
        // operand and the *wrong instruction* for an unsigned one, so skipping
        // the pass is not a lost optimisation but `4000000000 / 2` answering
        // -147483648. The IR stays well-formed, which is why nothing downstream
        // fails.
        analysis!("scalar_signedness", scalar_signedness::run),
        // Signed div/mod UB-guard elision — stamps
        // `DivGuard::ProvenPositiveDivisor` on the `ArithBinary` Div/Mod nodes
        // whose divisor is proven `>= 1`, so codegen drops the dead div-by-zero /
        // `INT_MIN / -1` guard. An unstamped node keeps its guard.
        optional(analysis!("div_guard", div_guard::compute)),
        // Value-range bounds-check elision — stamps `BoundsCheckPolicy::Elided`
        // on array indices proven within `[0, N)` of a static-length receiver (a
        // forward interval analysis with loop widening). Runs after
        // `index_signedness` / `div_guard`; an unproven index keeps `Checked`.
        optional(analysis!("range", range::run)),
        // Dominance-based bounds-check elision — stamps
        // `BoundsCheckPolicy::Elided` on an `arr[i]` guard already covered by an
        // identical guard earlier on the same straight-line path
        // (`arr[i] = arr[i] + arr[i-1]`, `a[i] op= a[i]`). Runs after `range` so
        // it only ever upgrades a still-`Checked` access.
        optional(analysis!("bounds_dom", bounds_dom::run)),
        // Dominance + affine-coverage bounds-check elision: an `arr[v + kA]` guard
        // already covered by an earlier dominating `arr[v + kD]` (`kD >= kA`) on
        // the same never-rebound base with proven-non-negative `v` — the monotonic
        // stencil / sweep shape. Runs after `range` / `bounds_dom` and reuses
        // `index_signedness`'s `nonneg` proof.
        optional(analysis!("bounds_redundancy", bounds_redundancy::run)),
        // Per-fn "is a generic-template body" stamp, placed before **every**
        // consumer: a freshly instantiated `Class<T>` method carries the template's
        // `true` and only this pass corrects it. Read earlier, the flag reports
        // every monomorphised stdlib container method as a template.
        analysis!("template_body", template_body::run, flips = template_body),
        // Fold an allocation / copy / free into one stamped `realloc`. Three
        // orderings pin it here: the free it subsumes was inserted by
        // `drop_insertion` (already run); the tier it gates on is `alloc_routing`'s;
        // and the template stamp it skips on is `template_body`'s, immediately
        // above — a *correctness* dependency, since on an un-instantiated template
        // every gate is answered by `TypeParam` on a body codegen never emits.
        //
        // Destroys nothing: it maintains the drop plan itself, the folded free
        // being the very free `drop_insertion` emitted for the allocation it
        // subsumes.
        rewrite!(
            "realloc_idiom",
            realloc_idiom::run,
            destroys = FactSet::NONE,
            requires = &["alloc_routing", "template_body"],
            flips = realloc_idiom
        ),
        // Relational bounds-check elision: an `arr[i]` whose index a chain of
        // difference relations proves within `[0, len)` where `range`'s
        // per-value intervals cannot. A forward *must* dataflow over the kernel
        // difference-bound domain, trusted only on convergence; reads `range`'s
        // nonneg proof for the lower bound.
        optional(analysis!(
            "relational",
            relational::run,
            requires = &["range"]
        )),
        // Recognise which functions are container accessors — a bounded read, a
        // bounded write, a length accessor — and stamp the shape, general over
        // the fault-guard shape. Immediately before its only consumer, because
        // the stamp holds clones of body subtrees. Both readers are optional, so
        // an un-run pass leaves every conditional fault on its checked path.
        optional(analysis!(
            "accessor_shape",
            relational::stamp_accessor_shapes,
            requires = &["relational"]
        )),
        // Conditional-fault elision: retarget a `recv.f(i) ?? d` whose fault the
        // relational proof discharges (a bounded read proven in bounds) to `f`'s
        // unchecked happy-path access, dropping the nullable box and the call.
        // Destroys nothing: it touches no allocation, so no cleanup
        // `drop_insertion` chose is left aimed at storage that moved.
        optional(rewrite!(
            "fault_lower",
            relational::elide_conditional_faults,
            destroys = FactSet::NONE,
            requires = &["relational", "accessor_shape"]
        )),
        // `fault_lower` removes throw sites: recompute what may raise, then
        // re-project it onto each call.
        optional(analysis!(
            "may_throw_post_fault",
            may_throw::compute,
            requires = &["fault_lower"],
            flips = may_throw
        )),
        optional(analysis!(
            "call_effects_post_fault",
            call_effects::run,
            requires = &["may_throw_post_fault"],
            flips = call_effects
        )),
        // Variable-divisor guard elision: folds `ProvenPositiveDivisor` into every
        // signed `Div` / `Mod` whose divisor `range` proved `>= 1` (the
        // `nonneg_values` interval with `lo >= 1`), the variable-divisor case
        // `div_guard` leaves alone. Runs after `div_guard` (literal half) and
        // `range` (fills `nonneg_values`).
        optional(analysis!(
            "positive_range",
            positive_range::run,
            requires = &["div_guard", "range"]
        )),
        // Loop-invariant divisor selection: stamps the magic-multiply half of the
        // plan on a signed `i64` Div/Mod whose divisor is loop-invariant, so
        // codegen replaces the in-loop `idiv` with a magic-multiply whose prep
        // LICM hoists out. Purely a profitability gate — the magic is a pure
        // function of the divisor, so a wrong stamp loses hoisting, never
        // miscompiles.
        optional(analysis!(
            "loop_invariant_divisor",
            loop_invariant_divisor::run
        )),
        // Per-fn effective return type (`void main` → `i32 main`).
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
        // Per-parameter `readonly` / `nocapture` bits — a writes-through walk (no
        // write lvalue roots at the param) plus a conservative escape walk (the
        // pointer reaches no capturing position). Runs after `param_abi_attrs`,
        // whose `derive` rebuilds `abi_attrs` and would otherwise clobber these
        // bits.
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
        // Inheritance closure, one stamp per dispatch circuit: the inclusive
        // per-exception list a `catch` arm matches, and the strict per-class
        // descendant list an `x is C` check accepts on top of `C` itself. One bit
        // covers both because one pass derives both from one index.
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
        // Per-class "does this `Shared<T>` handle ever cross a `spawn`?" — drives
        // codegen's atomic vs plain refcount. Reads the filled
        // `trait_dispatch_rows` so a `spawn` through a trait receiver resolves to
        // every override; an empty set keeps every class atomic.
        optional(analysis!(
            "thread_locality",
            thread_locality::run,
            requires = &["trait_dispatch_rows"]
        )),
        // Primitive→trait coercion boxes. Reads/extends `trait_dispatch_rows`,
        // which clears and rebuilds the table, so this must run after. Destroys
        // nothing: it fills a dispatch table, and no fact anyone derived is a
        // function of what was in it.
        rewrite!(
            "trait_box_synth",
            trait_box_synth::run,
            destroys = FactSet::NONE,
            requires = &["trait_dispatch_rows"]
        ),
        // Per-trait concrete-implementer tag set — codegen's `x is Trait`
        // membership test. Reads the finalised `trait_dispatch_rows` keys, so it
        // must run after `trait_box_synth`, which extends the table with
        // value-type coercion boxes.
        analysis!(
            "trait_impl_closure",
            trait_impl_closure::run,
            requires = &["trait_box_synth"],
            flips = trait_impl_closure
        ),
        // Per-class "may drop the `__type_id` RTTI header" set. Reads the
        // finalised trait dispatch tables to keep every tag-read class. Stores
        // the negative set, so an un-run pass keeps every header.
        analysis!(
            "rtti_layout",
            rtti_layout::run,
            requires = &["trait_impl_closure"],
            flips = rtti_layout
        ),
        // Which class-typed fields may live inside their parent. Reads the
        // class's stamped `RttiLayout` for the monomorphism half of its gate, so
        // it runs after `rtti_layout`; stores the positive set, whose absent
        // entry is the pointer field every class had before it.
        analysis!(
            "field_inline",
            field_inline::run,
            requires = &["rtti_layout"],
            flips = field_inline
        ),
        // Per-type field permutation, packing by descending alignment. Runs after
        // `field_inline` and reads its answer: an inlined child is a struct with its
        // own alignment, and ranking it as a pointer would sort the packing against
        // a width the field no longer has. A side table, absent entry = identity.
        analysis!(
            "field_layout",
            field_layout::run,
            requires = &["field_inline"],
            flips = field_layout
        ),
        // Whole-program "creates no `Weak<T>`" proof — lets the last-strong drop
        // skip the atomic weak decrement.
        analysis!(
            "shared_weak_usage",
            shared_weak_usage::run,
            flips = shared_weak_usage
        ),
        // Loop bounds-check hoisting: replaces a counted loop's per-iteration
        // `arr[i]` guard with one preheader precheck `n <= arr.length`. Runs after
        // `template_body` to skip templates by the stamped flag — hoisting one would
        // flip a guard its clone keeps but whose precheck it drops. Only writes
        // `Elided`.
        optional(analysis!("loop_bounds_hoist", loop_bounds_hoist::run)),
        // Per-fn faithful-libm intrinsic stamp (order-independent).
        analysis!(
            "intrinsic_lowering",
            intrinsic_lowering::run,
            flips = intrinsic_lowering
        ),
        // Which functions are referenced indirectly (a `trait_dispatch_rows`
        // slot, a `spawn` thunk, or an `async` resume) — codegen keeps these on
        // `ccc` and stamps `fastcc` on every other internal free function. Reads
        // the filled `trait_dispatch_rows` table, so it must run after it.
        analysis!(
            "address_taken",
            address_taken::run,
            requires = &["trait_dispatch_rows"],
            flips = address_taken
        ),
        // Interprocedural parameter non-negativity: seeds each fully-visible free
        // function's integer parameters with the join of their proven call-site
        // intervals and re-runs `range` on its body. `range` fills the intervals via
        // `nonneg_values`; `address_taken` proves every caller is a visible direct
        // call.
        optional(analysis!(
            "nonneg_params",
            nonneg_params::run,
            requires = &["range", "address_taken"]
        )),
        // Witness the truncation a container's own size accessor returns
        // (`return self.len as i32`), which no interval reaches (the domain routes a
        // field read to ⊤): the bound is the accessor's declared width. After
        // `accessor_shape` (whose stamp is the premise) and `nonneg_params` (which
        // writes the negative answer through `carry::narrowing_fit`).
        optional(analysis!(
            "length_narrowing",
            length_narrowing::run,
            requires = &["accessor_shape", "nonneg_params"]
        )),
        // Drop the `count < 0` guard of an array allocation whose count `range`
        // proved non-negative: `alloc_routing` decides the field too early to see
        // anything but a literal. After `nonneg_params`, the last writer of
        // `nonneg_values`.
        optional(analysis!(
            "malloc_check_downgrade",
            malloc_check_downgrade::run,
            requires = &["nonneg_params", "alloc_routing"]
        )),
        // Withhold the `llvm.assume` a callee cannot act on — the subset of
        // `nonneg_values` call-argument entries whose parameter the callee never
        // compares, indexes or divides with. After `nonneg_params`, so it filters
        // the final set. A negative set: an un-run pass leaves every assume. Its
        // failure mode is a pessimisation, never a miscompile.
        optional(analysis!(
            "assume_utility",
            assume_utility::run,
            requires = &["range", "nonneg_params"]
        )),
        // Per-access "may this field / index access say what its bytes hold?"
        // verdict, read by codegen's alias tag, value range and alignment. After
        // every row that builds an access; a node it misses keeps the
        // `Reinterpreted` default, which states nothing.
        analysis!("access_bytes", access_bytes::run),
        // Whole-program "a `hash_key` call survives" proof — gates the
        // process-random seed draw in `main`'s prologue. Last on purpose: it must
        // observe the *final* bodies, because a call it fails to see leaves the
        // two seed globals stored-nowhere and every hash keyed with zero — the
        // HashDoS hole.
        analysis!(
            "hash_key_usage",
            hash_key_usage::run,
            flips = hash_key_usage
        ),
    ];
    // The hook has nothing to apply while every row's declared set is empty by
    // construction. It is wired all the same: the day one of the three rewriting
    // rows declares what it destroys, the driver already applies it.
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
        "buf_count",
        "field_len",
        "index_signedness",
        "scalar_signedness",
        "div_guard",
        "range",
        "bounds_dom",
        "bounds_redundancy",
        "template_body",
        "realloc_idiom",
        "relational",
        "accessor_shape",
        "fault_lower",
        "may_throw_post_fault",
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
        "loop_bounds_hoist",
        "intrinsic_lowering",
        "address_taken",
        "nonneg_params",
        "length_narrowing",
        "malloc_check_downgrade",
        "assume_utility",
        "access_bytes",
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
}
