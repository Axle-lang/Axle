//! The analyses table — the ordered list of read-only stamps.
//!
//! This is the *policy* half of the analyses phase: which analyses run, in
//! which order, and which `analyses_run` bit each flips. The *mechanism* (run in
//! order, time each, fire `on_ran`, validate order) is
//! [`axle_sema_kernel::pass::Pipeline`].
//!
//! Order is load-bearing and authored here as data, not code. The `requires`
//! column names the real intra-phase data dependencies;
//! [`Pipeline::try_new`](axle_sema_kernel::pass::Pipeline::try_new) rejects a
//! violated order in every build profile (it never re-sorts). Dependencies on
//! passes outside this phase (e.g. `alloc_routing` reading the transform
//! `uninit_alloc`'s result) are honoured by phase ordering in `orchestrate`, not
//! expressible here.
//!
//! Most rows are a [`StampPass`], the adapter for a pass that derives facts and
//! destroys none — its invalidation set is empty by construction, so it has
//! nothing to declare. The three that **rewrite** (`realloc_idiom`,
//! `fault_lower`, `trait_box_synth`) are a [`RewritePass`] and declare, each
//! answering `FactSet::NONE` for a reason written at its row. "Destroys nothing,
//! and here is why" is a different statement from "nobody looked", and only the
//! adapter can tell them apart.

use axle_hir::HirProgram;

use axle_sema_kernel::error::KernelError;
use axle_sema_kernel::pass::{
    always, no_hook, OrderSpec, PassTier, Pipeline, PipelineEntry, RewritePass, StampPass,
};

use super::*;
use crate::hir_passes::realloc_idiom;
use crate::pass::facts::{self, FactSet};

/// What the analyses phase needs from the run: whether the optional rows run at
/// all.
///
/// The level, reduced to the one question this table asks of it. `-O0` clears it
/// and every row marked `optional` is skipped.
pub(crate) struct AnalysesCtx {
    pub(crate) run_optional: bool,
}

/// The analyses table's row type: it derives onto the program and reports
/// nothing.
type Row = PipelineEntry<HirProgram, (), AnalysesCtx, FactSet>;

/// One analysis row: its label, its intra-phase `requires`, the compute entry
/// point, and the `analyses_run` bit it flips on completion.
///
/// Mandatory by default. A row opts out through [`optional`], which is the safe
/// direction: forgetting the marker costs a pass that runs when it need not,
/// while a wrong `optional` is a `-O0` that miscompiles.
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
/// A rewrite is not a [`StampPass`] row: the adapter's whole claim is "only ever
/// adds", which for a rewrite is not true. This one declares its invalidation set
/// instead, and every use below says why its answer is what it is.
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
/// A claim, not a convenience. The row is asserting that with it skipped the
/// program still compiles to correct code, because the stamp it would have
/// written defaults to the conservative answer — and every row wearing this says
/// which answer that is, in its own comment. A wrapper rather than a macro
/// argument because `optional(analysis!(…))` reads as what it is at the call
/// site, and because `requires` / `flips` are idents the marker would be
/// ambiguous with.
///
/// The two differential guards are what hold the claim: identical diagnostics
/// (`axle_sema/tests/transform_independence.rs`) and identical runtime behaviour
/// (`axle_cli`'s `opt_floor_equivalence`) at the floor.
fn optional(row: Row) -> Row {
    Row {
        tier: PassTier::Optimise,
        gate: |c: &AnalysesCtx, _: &()| c.run_optional,
        ..row
    }
}

/// Build the analyses table.
///
/// A row carries `flips` when its bit is raised **by the schedule**, through
/// `on_ran`, once the pass returns. A row without it is one of two things, and
/// its own comment says which: either its absent stamp is already the
/// conservative answer and no bit is owed, or the pass raises its bit **from
/// inside its own body** because the bit says something the schedule cannot see
/// — `accessor_shape` and `class_invariants` are stamped that way, the first
/// because its payload is a clone of a body subtree and goes stale the moment
/// anything rewrites one. So `flips` is not the same question as "does this
/// analysis have a bit"; grep the pass before concluding it has none.
///
/// # Errors
/// A [`KernelError`] schedule variant when the authored table violates its own
/// `requires` column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
pub(super) fn analyses_table() -> Result<Pipeline<HirProgram, (), AnalysesCtx, FactSet>, KernelError>
{
    let rows: Vec<Row> = vec![
        // `may_throw` fixpoint: which user functions can propagate an
        // exception. Drives codegen's polling-skip optimisation.
        analysis!("may_throw", may_throw::compute, flips = may_throw),
        // Tail-call detector — codegen reads `tail_call_sites` after
        // `build_call` and stamps the LLVM `tail` qualifier.
        analysis!("tail_call", tail_call::compute, flips = tail_call),
        // Project the tail-call site set onto each `Call` node's
        // `effect.tail_position`. Reads `tail_call`'s result.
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
        // Per-fn call-graph `nofree` — raises `no_free` on every user
        // function whose transitive callees never free. Reads `purity`'s
        // native whitelist (a proven-nofree native callee is safe) and
        // `arena_usage`'s `uses_arena` (an arena reset frees), so it runs
        // after both. `arena_usage` is a *correctness* dependency (a function
        // whose `uses_arena` was not stamped would miss its arena-reset free
        // and be stamped `nofree` → LLVM hoists a load across the reset → UAF),
        // so it is encoded in `requires` and enforced by `Pipeline::try_new` in
        // every build profile, not left to the pinned-order test alone. No
        // `AnalysesRun` bit — it only ever *adds* a `nofree` to `purity`, so an
        // un-run pass leaves the strict body-local classification untouched
        // (correct, just less hoisting), like `div_guard` / `range`.
        optional(analysis!(
            "nofree",
            nofree::run,
            requires = &["purity", "arena_usage"]
        )),
        // Per-ctor "all fields initialised" — drives the
        // skip-pre-ctor-memset optimisation. (FFI-string ownership runs
        // earlier, before async lowering; see `orchestrate`.)
        // `may_throw` is a correctness dependency: `ctor_init`'s
        // `ctor_inits_all = !f.may_throw && …` gate skips the pre-ctor memset
        // for a throw-free ctor, so if `may_throw` were not stamped first a
        // possibly-throwing ctor would wrongly skip the memset and leak garbage
        // into unwritten `Shared<T>` slots (unwind-path double-free). Encoded in
        // `requires` so `Pipeline::try_new` enforces it in every build profile,
        // not just the pinned-order test.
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
        // Per-loop "body has outer-continue" classification — drives
        // codegen's increment-folded vs dedicated update-bb choice.
        analysis!("loop_shape", loop_shape::run, flips = loop_shape),
        // Per-allocation-site tier decision — stamps `HirAllocStrategy`.
        // Runs after the `uninit_alloc` transform (phase-ordered in
        // `orchestrate`), so no intra-phase `requires`.
        analysis!("alloc_routing", alloc_routing::run, flips = alloc_routing),
        // Per-loop arena-scope classification.
        analysis!(
            "loop_arena_scope",
            loop_arena_scope::compute,
            flips = loop_arena_scope
        ),
        // Per-loop trip-count bound — read by codegen's back-edge `!prof` weight
        // and by `loop_unroll` below, which is why it runs **first** of the two:
        // a loop whose count is provably tiny cannot repay a vector body, and the
        // directive pass can only know that if the bound is already stamped.
        // Still after the `auto_vectorize` transform (phase-ordered in
        // `orchestrate`), so it sees the rewritten main loop and its residual tail
        // rather than the pre-rewrite loop neither of them is. No `AnalysesRun`
        // bit: an unproven loop keeps `HirTripCount::Unknown`, which is precisely
        // the weight every loop carried before the pass existed, so an un-run pass
        // forfeits a refinement and changes nothing else (like `range` /
        // `div_guard`).
        optional(analysis!("trip_count", trip_count::run)),
        // Per-loop unroll/vectorize directive. Reads the trip count above.
        analysis!("loop_unroll", loop_unroll::run, flips = loop_unroll),
        // Complete the index length-source stamp with the declaring local's
        // const buffer count — the second source of a length, which lowering
        // cannot see from the receiver type.
        //
        // **Mandatory**, and it has no `AnalysesRun` bit to say so. It is not
        // the refinement it looks like: "a redundant header load where a
        // constant was available, never a dropped guard" is the tempting
        // reading, and it is false in the dangerous direction. Skipped, the
        // access reaches codegen with
        // no usable length source and codegen emits **no bounds guard at all**:
        // `optimize/frontier/bounds_empty_array_index_zero_traps.axle` reads
        // slot 0 of a zero-length buffer and exits 0 instead of trapping.
        // Measured by `opt_floor_equivalence` the day the row was marked
        // optional. The absent stamp is not the conservative answer, so this
        // row runs at every level.
        analysis!("len_source", len_source::run),
        // Drop `HirLocal::static_buf_count` on any local the body re-binds. It is
        // stamped from the declaring initialiser and nothing invalidates it, so
        // a re-bound local otherwise keeps the *first* buffer's count — larger
        // than the real length when the re-binding shrank it, which un-guards an
        // overrun rather than adding a redundant check. Runs after `len_source`,
        // which needs the counts to decide `Const` vs `Header`, and before the
        // three consumers that read the field directly (`range`, `bounds_dom`,
        // and codegen's typed `[N x T]` GEP).
        // No `requires` on `len_source`. The two are ordered — `len_source`
        // reads the counts this row then prunes — but the edge claimed a
        // dependency that does not exist: nothing here reads what `len_source`
        // wrote, and `len_source` is optional while this row is not. What the
        // edge meant is a position, and the row order states positions.
        analysis!("buf_count", buf_count::run),
        // Complete the length stamp for a **field**-rooted receiver, the case
        // `len_source` leaves at `Header` because there is no declaring local
        // to read a count off. A field every write in the program fills with
        // the same compile-time count has that count for every instance, so
        // the access reads `Const(n)`: codegen compares against an integer
        // instead of a header load, and the elision passes below get a length
        // they can name. Placed after `len_source`, whose `Header` stamp it
        // refines, and before every consumer of the field (`range`,
        // `bounds_dom`, codegen's typed GEP).
        //
        // Optional, and it is: skipped, every one of those accesses keeps the
        // `Header` stamp `len_source` gave it and codegen guards against the
        // very word the constant was read from — the same length, loaded
        // rather than folded.
        optional(analysis!("field_len", field_len::run)),
        // Per-expression signedness stamps on index / range exprs.
        analysis!(
            "index_signedness",
            index_signedness::run,
            flips = index_signedness
        ),
        // Per-scalar-op signedness stamp on arithmetic / comparison /
        // cast nodes (`sdiv`/`udiv`, `S*`/`U*`, `sext`/`zext`,
        // `sitofp`/`uitofp`). Mandatory: the `Signed` default is the right
        // answer for a signed operand and the *wrong instruction* for an
        // unsigned one, so skipping the pass is not a lost optimisation but
        // `4000000000 / 2` answering -147483648. There is nothing downstream
        // to fail either — the IR is well-formed, it computes something else.
        // No `AnalysesRun` bit: nothing queries whether the stamp was
        // written, it is read directly off each node.
        analysis!("scalar_signedness", scalar_signedness::run),
        // Signed div/mod UB-guard elision — stamps `div_guard_safe` with
        // the `ArithBinary` Div/Mod nodes whose divisor is proven `>= 1`,
        // so codegen drops the dead div-by-zero / `INT_MIN / -1` guard. No
        // `AnalysesRun` bit — an empty set keeps every guard (correct, just
        // unoptimised), like `scalar_signedness`.
        optional(analysis!("div_guard", div_guard::compute)),
        // Value-range bounds-check elision — stamps `BoundsCheckPolicy::Elided`
        // on array indices proven within `[0, N)` of a static-length receiver
        // (a forward interval analysis with loop widening). Runs after
        // `index_signedness` / `div_guard`. No `AnalysesRun` bit — an unproven
        // index keeps the conservative `Checked` default, so an un-run pass
        // can only lose optimisation, never miscompile (like `div_guard`).
        optional(analysis!("range", range::run)),
        // Dominance-based bounds-check elision — stamps
        // `BoundsCheckPolicy::Elided` on an `arr[i]` guard already covered by
        // an identical guard earlier on the same straight-line path
        // (`arr[i] = arr[i] + arr[i-1]`, `a[i] op= a[i]`). Runs after `range`
        // so it only ever upgrades a still-`Checked` access. No `AnalysesRun`
        // bit — a duplicate it cannot prove dominated keeps the conservative
        // guard, so an un-run pass can only lose optimisation (like `range`).
        optional(analysis!("bounds_dom", bounds_dom::run)),
        // Dominance + affine-coverage bounds-check elision — stamps
        // `BoundsCheckPolicy::Elided` on an `arr[v + kA]` guard already
        // covered by an earlier, dominating `arr[v + kD]` (`kD >= kA`) on the
        // same never-rebound base with a proven-non-negative `v` (the
        // monotonic stencil / sweep shape `dst[b+2] = …; a[b]; a[b+1]`). Runs
        // after `range` / `bounds_dom` so it only upgrades a still-`Checked`
        // access, and after `index_signedness` whose `nonneg` proof it reuses.
        // No `AnalysesRun` bit — an access it cannot prove covered keeps the
        // conservative guard, so an un-run pass can only lose optimisation
        // (like `range` / `bounds_dom`).
        optional(analysis!("bounds_redundancy", bounds_redundancy::run)),
        // Per-fn "is a generic-template body" stamp. Placed before **every**
        // consumer of the flag, not merely before `loop_bounds_hoist`: a freshly
        // instantiated `Class<T>` method is cloned from its template carrying the
        // template's `true`, and only this pass corrects it. Read any earlier and
        // the flag reports every monomorphised stdlib container method as a
        // template — a stale answer no reader can detect.
        analysis!("template_body", template_body::run, flips = template_body),
        // Fold an allocation / copy / free into one stamped `realloc`. Three
        // orderings pin it here and nowhere else: the free it subsumes is
        // inserted by `drop_insertion` (already run, in the checks half); the
        // allocation tier it gates on is decided by `alloc_routing`; and the
        // template stamp it skips on is `template_body`'s, immediately above.
        // The last is a *correctness* dependency, not a refinement — on an
        // un-instantiated template every gate is answered by `TypeParam`
        // (`ArrayElementCleanup::classify` has no arm for it, so the free reads
        // block-only and the allocation not-zero-filled for every element type
        // at once) on a body codegen never emits, so folding there consumes the
        // very shape each substituted clone is recognised by. Read the flag
        // before `template_body` and it is the template's own `true`, which
        // every clone inherits — the pass would then skip everything.
        //
        // Destroys nothing, and the reason is that it maintains the drop plan
        // itself: the free it folds away is the very free `drop_insertion`
        // emitted for the allocation it subsumes, so the cleanups still match
        // the allocations after it as they did before. A rewrite that repairs
        // what it disturbs declares nothing — which is a different statement
        // from a rewrite nobody looked at, and the point of making it say so.
        rewrite!(
            "realloc_idiom",
            realloc_idiom::run,
            destroys = FactSet::NONE,
            requires = &["alloc_routing", "template_body"],
            flips = realloc_idiom
        ),
        // Relational bounds-check elision — stamps `BoundsCheckPolicy::Elided`
        // on an `arr[i]` whose index a chain of difference relations proves
        // within `[0, len)` (`if (n <= a.length) { while (i < n) { a[i] } }`, a
        // grow-capacity staircase merge), where `range`'s per-value intervals
        // cannot (the length is a runtime `.length`, the bound another
        // variable). A forward *must* dataflow over the kernel difference-bound
        // domain, trusted only on convergence; reads `range`'s nonneg proof for
        // the lower bound (`requires`). No `AnalysesRun` bit — an unproven
        // access keeps the conservative `Checked`, so an un-run pass can only
        // lose optimisation, never miscompile (like `range` / `bounds_dom`).
        optional(analysis!(
            "relational",
            relational::run,
            requires = &["range"]
        )),
        // Conditional-fault elision: retarget a `recv.f(i) ?? d` whose fault the
        // relational proof discharges (a bounded read proven in bounds) to `f`'s
        // unchecked happy-path access — dropping the nullable box + the call.
        // General over the fault-guard shape, not container-specific.
        // Recognise, once, which functions are container accessors — a bounded
        // read, a bounded write, a length accessor — and stamp the shape on the
        // function. Immediately before its only consumer, because the stamp
        // holds clones of body subtrees: a pass rewriting a body between the two
        // would leave it describing a body that no longer exists.
        //
        // Optional, and its two readers are the same: `length_narrowing` opens
        // with `if !analyses_run.accessor_shape { return; }`, and `fault_lower`
        // below is optional too, so an un-run pass leaves every conditional
        // fault on its checked path — correct, just unelided.
        optional(analysis!(
            "accessor_shape",
            relational::stamp_accessor_shapes,
            requires = &["relational"]
        )),
        // An un-run pass elides nothing: the `?? d` keeps its nullable box and
        // the bounded read keeps its guard, which is the shape the program had
        // before this pass existed.
        // Destroys nothing: it retargets a call and drops a nullable box,
        // touching no allocation, so no cleanup `drop_insertion` chose is left
        // aimed at storage that moved.
        optional(rewrite!(
            "fault_lower",
            relational::elide_conditional_faults,
            destroys = FactSet::NONE,
            requires = &["relational", "accessor_shape"]
        )),
        // Variable-divisor guard elision — extends `div_guard_safe` with every
        // signed `Div` / `Mod` whose divisor `range` proved `>= 1`
        // (`nonneg_values` interval with `lo >= 1`), the sound recovery of the
        // variable-divisor case `div_guard` documents. Runs after `div_guard`
        // (which *creates* the set, overwriting it) and `range` (which fills
        // `nonneg_values`), both named in `requires`. No `AnalysesRun` bit — it
        // only ever adds a proven-safe node, so an un-run pass keeps the strict
        // literal-only set (correct, just less elision), like `div_guard`.
        optional(analysis!(
            "positive_range",
            positive_range::run,
            requires = &["div_guard", "range"]
        )),
        // Loop-invariant divisor selection — stamps `loop_invariant_divisors`
        // with the signed `i64` Div/Mod nodes whose divisor is loop-invariant,
        // so codegen replaces the in-loop `idiv` by a magic-multiply whose
        // `(M, shift)` prep (`axle_sdiv_magic`, `memory(none)`) LICM hoists out.
        // Purely a profitability gate: the magic is a pure function of the
        // divisor, so an un-stamped node keeps the hardware `idiv` and a
        // wrongly-stamped one can only lose hoisting, never miscompile.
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
        // Per-fn implicit-tail-return shape. Reads
        // `effective_return_type`.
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
        // Per-parameter `readonly` / `nocapture` bits — a writes-through
        // walk (no write lvalue roots at the param) plus a conservative
        // escape walk (the pointer reaches no capturing position). Runs
        // after `param_abi_attrs`, whose `derive` rebuilds `abi_attrs`
        // and would otherwise clobber these bits.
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
        // descendant list an `x is C` check accepts on top of `C` itself. One
        // bit covers both because one pass derives both from one index.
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
        // Per-class "does this `Shared<T>` handle ever cross a `spawn`?"
        // fact — drives codegen's atomic vs. plain load/add/sub/store
        // choice on the strong refcount. Reads the filled `trait_dispatch_rows`
        // table to resolve a `spawn` through a trait-typed receiver to
        // every concrete override, so it must run after it. No
        // `AnalysesRun` bit — an empty set (an un-run pass, or a program
        // with no `Shared<T>`) keeps every class on the atomic path,
        // correct, just unoptimised, like `range` / `div_guard`.
        optional(analysis!(
            "thread_locality",
            thread_locality::run,
            requires = &["trait_dispatch_rows"]
        )),
        // Primitive→trait coercion boxes. Reads/extends `trait_dispatch_rows`,
        // which clears and rebuilds the table, so this must run after.
        // No `AnalysesRun` bit — verified through the dispatch it emits.
        // Destroys nothing: it fills a dispatch table, and no fact anyone
        // derived is a function of what was in it.
        rewrite!(
            "trait_box_synth",
            trait_box_synth::run,
            destroys = FactSet::NONE,
            requires = &["trait_dispatch_rows"]
        ),
        // Per-trait concrete-implementer tag set — codegen's `x is Trait`
        // membership test. Reads the finalised `trait_dispatch_rows` keys, so it
        // must run after `trait_box_synth` (which extends the table with
        // value-type coercion boxes).
        analysis!(
            "trait_impl_closure",
            trait_impl_closure::run,
            requires = &["trait_box_synth"],
            flips = trait_impl_closure
        ),
        // Per-class "may drop the `__type_id` RTTI header" set. Reads the
        // finalised trait dispatch tables (`trait_dispatch_rows` implementers +
        // `trait_impl_closure` boxes) to keep every tag-read class, so it
        // must run after `trait_impl_closure`. Stores the negative set, so
        // an un-run pass keeps every header (safe default).
        analysis!(
            "rtti_layout",
            rtti_layout::run,
            requires = &["trait_impl_closure"],
            flips = rtti_layout
        ),
        // Which class-typed fields may live inside their parent. Reads the
        // class's stamped `RttiLayout` for the monomorphism half of its gate,
        // so it runs after `rtti_layout`; stores the positive set, whose absent
        // entry is the pointer field every class had before it.
        analysis!(
            "field_inline",
            field_inline::run,
            requires = &["rtti_layout"],
            flips = field_inline
        ),
        // Per-type field permutation, packing by descending alignment. Runs
        // **after** `field_inline` and reads its answer: an inlined child is a
        // struct with its own alignment, not the pointer its type says, and
        // ranking it as a pointer would sort the packing against a width the
        // field no longer has. Stores the permutation as a side table whose
        // absent entry *is* the identity, so an un-run pass lays every type out
        // exactly as declared.
        analysis!(
            "field_layout",
            field_layout::run,
            requires = &["field_inline"],
            flips = field_layout
        ),
        // Whole-program "creates no `Weak<T>`" proof — lets the last-strong
        // drop skip the atomic weak decrement. Reads only HIR shape (bodies +
        // types), so it has no analysis dependency.
        analysis!(
            "shared_weak_usage",
            shared_weak_usage::run,
            flips = shared_weak_usage
        ),
        // Loop bounds-check hoisting — replaces a counted loop's per-iteration
        // `arr[i]` guard with one preheader precheck `n <= arr.length`. Runs
        // AFTER `template_body` so it can skip generic templates by the stamped
        // `is_template_body` flag (hoisting a template would flip a guard the
        // carried generic-body clone keeps but whose precheck it drops — an
        // unsound elision); the concrete instance is hoisted here instead. Only
        // ever writes `Elided`, so an un-run pass keeps every guard.
        optional(analysis!("loop_bounds_hoist", loop_bounds_hoist::run)),
        // Per-fn faithful-libm intrinsic stamp (order-independent).
        analysis!(
            "intrinsic_lowering",
            intrinsic_lowering::run,
            flips = intrinsic_lowering
        ),
        // Which functions are referenced indirectly (a `trait_dispatch_rows`
        // slot, a `spawn` thunk, or an `async` resume) — codegen keeps
        // these on `ccc` and stamps `fastcc` on every other internal
        // free function. Reads the filled `trait_dispatch_rows` table, so it
        // must run after it.
        analysis!(
            "address_taken",
            address_taken::run,
            requires = &["trait_dispatch_rows"],
            flips = address_taken
        ),
        // Interprocedural parameter non-negativity — seeds each fully-visible
        // free function's integer parameters with the join of their proven
        // call-site argument intervals and re-runs `range` on its body, so a
        // `/` / `%` non-negative only through the parameter lowers unsigned.
        // Runs after `range` (which fills the call-argument intervals it reads
        // via `nonneg_values`) and `address_taken` (the visibility witness it
        // relies on to prove all callers are visible direct calls). Both are
        // named in `requires` so `Pipeline::try_new` enforces the order in
        // every build profile. No `AnalysesRun` bit — it only ever *adds*
        // proven-non-negative operands to `nonneg_values`, so an un-run pass
        // keeps the signed form (correct, just unoptimised), like `range` /
        // `div_guard`.
        optional(analysis!(
            "nonneg_params",
            nonneg_params::run,
            requires = &["range", "address_taken"]
        )),
        // Witness the truncation a container's own size accessor returns
        // (`return self.len as i32`), which no interval can reach: the domain
        // routes a field read to ⊤. The bound is the accessor's declared width —
        // a container handing its size back as `i32` cannot hold more than
        // `i32::MAX` elements without its accessor lying about its own field.
        //
        // Placed here for two reasons that between them leave one window: after
        // `accessor_shape`, whose stamp is the whole premise, and after
        // `nonneg_params`, which re-interprets bodies through `range` and whose
        // `carry::narrowing_fit` writes the negative answer too — a witness
        // stamped earlier would be cleared on a final binary. No `AnalysesRun`
        // bit: it only ever adds a witness, so an un-run pass keeps the
        // unflagged truncation (correct, just unfolded).
        optional(analysis!(
            "length_narrowing",
            length_narrowing::run,
            requires = &["accessor_shape", "nonneg_params"]
        )),
        // Drop the `count < 0` guard of an array allocation whose count `range`
        // proved non-negative. `alloc_routing` owns the field but decides long
        // before any interval exists, so it can only see a literal; this asks the
        // same question once the facts are there. After `nonneg_params`, the last
        // writer of `nonneg_values`, so a count proven only through a seeded
        // parameter counts too. No `AnalysesRun` bit — it only ever *removes* a
        // guard on proof, so an un-run pass keeps every one (correct, just
        // unoptimised), like `range` / `div_guard` / `nonneg_params`.
        optional(analysis!(
            "malloc_check_downgrade",
            malloc_check_downgrade::run,
            requires = &["nonneg_params", "alloc_routing"]
        )),
        // Withhold the `llvm.assume` a callee cannot act on — the subset of
        // `nonneg_values`' call-argument entries whose parameter the callee
        // never compares, indexes or divides with. Runs after `nonneg_params`,
        // the last writer of `nonneg_values`, so it filters the final set.
        // No `AnalysesRun` bit — the stamp is a *negative* set, so an un-run
        // pass leaves it empty and every assume is emitted, which is the
        // behaviour it refines. The failure it guards against is a
        // pessimisation (a withheld fact costs a real bounds elision and
        // nothing reports it), never a miscompile.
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
        // process-random seed draw in `main`'s prologue. Last on purpose:
        // it must observe the *final* bodies, because a call it fails to
        // see leaves the two seed globals stored-nowhere and every hash
        // keyed with zero (the HashDoS hole), while a call it sees in
        // dead code costs one runtime draw. Reads only HIR shape, so it
        // has no analysis dependency.
        analysis!(
            "hash_key_usage",
            hash_key_usage::run,
            flips = hash_key_usage
        ),
    ];
    // Every row is a `StampPass`, whose declared set is empty by construction, so
    // the hook has nothing to apply today. It is wired all the same: the day one
    // of the three rewriting rows here declares what it destroys, the driver is
    // already the thing that applies it.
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
