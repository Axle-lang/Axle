//! Catalogue of LLVM function attributes for the runtime helpers
//! Axle's codegen emits (`axle_*`, `malloc` / `calloc` / `free`).
//!
//! Centralises every per-symbol attribute decision into a single
//! keyed table — new attributes land by adding a column to
//! [`RuntimeAttrSet`] + a row to [`CATALOG`]. The catalog covers
//! `nounwind`, `noreturn`, return-position `noalias`, `nofree`,
//! `nosync`, `willreturn`, `cold`, `speculatable`, `noinline`,
//! `allocsize`, `allockind`,
//! `alloc_family`, and the typed `memory(...)` summary (the `memory`
//! column, mapped onto the kernel spec by `attr::api::memory_effect_spec`).
//!
//! A row is a set of *facts*; [`RuntimeAttrSet::plan`] projects it onto the
//! kernel's [`FnAttrPlan`], and `apply_fn_plan` is the single site that
//! attaches anything. The projection is what makes a row testable: a plan is
//! a value with `PartialEq`, so "what does `malloc`'s row come to" is an
//! equality assertion needing no LLVM context and no printed IR to search —
//! and the plan is screened whole before the first attribute lands, so a row
//! naming an `allocsize` argument the declaration does not have is refused
//! here instead of at a module-wide `verify()`.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::attr;
use axle_codegen_kernel::{apply_fn_plan, AllocSizePlan, AttrKind, FnAttrPlan, ReturnAttrPlan};
use axle_common::abi::host_symbol as host_sym;
use axle_common::abi::runtime_fn::never_returns;
use axle_common::abi::stdlib_text;
use axle_common::abi::symbol as sym;
use axle_hir::analysis::MemoryEffect;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Bool-flagged attribute set for a single runtime symbol. Adding
/// a new attribute is one line in this struct + one column in
/// [`CATALOG`] + one line in [`RuntimeAttrSet::plan`].
#[derive(Debug, Clone, Copy, Default)]
struct RuntimeAttrSet {
    /// Function never unwinds. Lets LLVM elide unwind-table entries
    /// and fold calls across throwing user-fn calls in the same BB.
    nounwind: bool,
    /// Each call returns a pointer distinct from every other live
    /// pointer (libc allocator semantics). Stamped on the return
    /// position, not the function. Critical for vectorising
    /// `out[i] = a[i] * b[i]` style loops without TBAA.
    returns_noalias: bool,
    /// Function does not free any memory the caller can observe.
    /// Lets LLVM hoist loads across the call.
    nofree: bool,
    /// Function does not synchronise (no atomics on observable
    /// state). Permits cross-call CSE in multi-threaded code.
    nosync: bool,
    /// Function is guaranteed to return (no infinite loops, no
    /// unbounded recursion). Pairs naturally with `nounwind`.
    willreturn: bool,
    /// Function is on the cold path (throw / panic / abort).
    /// LLVM lays the body off the hot icache line and skips it for
    /// inlining unless explicitly forced. Independent of
    /// `noreturn` — a cold helper that returns (e.g. the polling
    /// `axle_native_throw`) still benefits.
    cold: bool,
    /// `speculatable` — no side effects and safe to execute
    /// unconditionally. Lets LICM hoist a loop-invariant call out of a
    /// conditionally-executed loop block into the preheader (the whole win
    /// of `axle_sdiv_magic`: its magic prep is lifted above the loop even
    /// though the divisor-eligibility branch guards it). Stronger than
    /// `memory(none)` alone, which does not by itself license speculation
    /// past a guard.
    speculatable: bool,
    /// `noinline` — the inliner must never fold this body into the caller.
    /// Load-bearing for `axle_sdiv_magic`: its body carries its own loop, so
    /// inlining it into a hot loop would sink that loop inside — unhoistable.
    /// Kept out-of-line, the whole call is a single LICM-hoistable unit.
    noinline: bool,
    /// `allocsize(elt_size_arg [, num_elts_arg])` — tells LLVM the
    /// allocation size at the call site is computed from the given
    /// argument indices. `num_elts_arg: None` is the `malloc`-shape
    /// (a single size argument); naming it is the `calloc`-shape
    /// (total = arg[num_elts_arg] * arg[elt_size_arg]). Critical for
    /// malloc-like CSE/DCE/hoist : LLVM can reason about the returned
    /// buffer's size without re-deriving it from the allocator's body.
    ///
    /// Named rather than a pair of positional `u32`s because the two
    /// indices are *swapped* between the two shapes — `malloc` sizes from
    /// argument 0, `calloc` from argument 1 — so a positional pair reads
    /// the same either way round (CONV-014).
    allocsize: Option<AllocSizePlan>,
    /// `allockind` value (`"alloc,uninitialized"` for malloc /
    /// arena / shared / huge_alloc ; `"alloc,zeroed"` for calloc /
    /// huge_calloc). Tells LLVM the function is a fresh allocation
    /// returning either uninitialized or zero-initialised memory.
    /// Pairs with `alloc_family` to partition the allocator graph.
    allockind: Option<&'static str>,
    /// `alloc-family` value (`"malloc"`, `"axle_shared"`,
    /// `"axle_huge"`). LLVM uses the family tag to know that two
    /// allocators from different families never share a free
    /// function — `axle_shared_alloc` returns can't be `free`d,
    /// `__axle_runtime_huge_alloc` returns can't be `axle_shared_free`d,
    /// etc.
    alloc_family: Option<&'static str>,
    /// The typed `memory(...)` summary — **a required verdict**, not an
    /// option.
    ///
    /// It is required because the alternative is indistinguishable from a
    /// choice: an absent summary and a deliberate refusal to bound the
    /// callee emit the same IR, so a row nobody classified reads exactly
    /// like one somebody thought about. Thirty-eight of these fifty rows
    /// were in the first state.
    ///
    /// What an absent summary costs is not a missing hint but a wrong one.
    /// LLVM's default for a declaration is read-write on **every** location,
    /// so an un-summarised call kills every hoisted load, every load of a
    /// module global, and any vectorisation across it. For `malloc` /
    /// `calloc` / `free` `TargetLibraryInfo` supplies the summary at
    /// `-O >= 1`; for a name LLVM has never heard of — every `axle_*` symbol
    /// here — this table is the only description there is, and at `-O0` no
    /// inference pass runs for anyone.
    ///
    /// [`MemoryEffect::Unknown`] is therefore the *written* refusal: it
    /// emits nothing, exactly as before, but it has to be typed out and it
    /// has to be justified above the row. The direction each verdict runs is
    /// asymmetric and every comment must say which way: **an under-claim is
    /// a silent miscompile** (LLVM forwards a load across a call that did
    /// write it), **an over-claim is only a lost optimisation**.
    memory: MemoryEffect,
    /// This row is a stdlib **native** (`@link_name`) string producer —
    /// declared via the bodyless native path, not `declare_runtime_fn`.
    /// Its purity is not analysed (no Axle body), so [`apply`] never runs;
    /// [`apply_if_native_producer`] is the gate that stamps its producer
    /// columns (`returns_noalias` / `nofree` / `willreturn`) on the native
    /// declaration, mirroring [`apply_if_readonly_query`] for the pure-read
    /// rows. `nounwind` is already stamped upstream for every extern "C" fn.
    native_producer: bool,
}

/// Per-symbol catalogue. Entries are matched by `==` against the
/// runtime symbol name passed to [`apply`]. Symbols absent from the
/// catalogue keep the LLVM default (pessimistic).
/// The `memory(...)` verdicts, stated once for the whole table.
///
/// **Bounded — four shapes.** `ReadOnly`: a pure reader of memory the caller
/// can name. `InaccessibleMemRead`: takes no pointer, reports on runtime- or
/// allocator-private state. `InaccessibleMem`: the malloc shape — the storage
/// it hands out (or takes back into its own pool) is memory no caller could
/// name before the call, which is LLVM's own summary for `malloc`.
/// `ArgAndInaccessibleMem`: that, plus the pointer arguments a release or an
/// out-parameter writer touches — and still no caller global, so a load of one
/// stays live across the call.
///
/// **Unbounded — three arguments, and each row that claims one is listed in
/// `every_row_states_a_memory_verdict_and_every_refusal_is_named`.**
///
/// 1. *Synchronisation edges* (refcount, mutex). Bounding the locations would
///    let LLVM sink a plain store to a global past a `Release` the program
///    relies on publishing; the acquiring thread would not see it, and nothing
///    on the failing path would name this table. The hot refcount path is
///    emitted inline as IR (`alloc/refcount.rs`), so the refusal costs the
///    cold fallback and nothing else.
/// 2. *Drives user code* (await, join, the finalizer drain). It reaches
///    whatever that code reaches; a summary would let LLVM forward a load
///    across a suspension — a miscompile, not a lost fold.
/// 3. *Cold* (throw, panic, exit). Ends the program or leaves the frame, with
///    no hot code around it for a summary to buy anything.
///
/// A row deviating from its family says so above itself; a row that follows it
/// says nothing, because saying it fifty times is how a table stops being read.
const CATALOG: &[(&str, RuntimeAttrSet)] = &[
    // Loop-invariant division magic prep: a pure integer transform —
    // `memory(none)` (reads/writes nothing) plus nounwind/nofree/nosync/
    // willreturn — so LLVM's LICM hoists the call out of a loop with a
    // loop-invariant divisor, leaving only the cheap multiply in the body.
    (
        sym::SDIV_MAGIC,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            // Total and side-effect-free (it returns unused zeros for the
            // `d ∈ {−1,0,1}` the divisor-eligibility branch guards it behind),
            // so LICM may hoist the call past that guard to the preheader.
            speculatable: true,
            // Its body has its own loop; inlining it into the caller's hot loop
            // would sink that loop inside — unhoistable. Out-of-line, the whole
            // call hoists as one unit.
            noinline: true,
            memory: MemoryEffect::None,
            ..STUB
        },
    ),
    // Host last-level cache size: probed once and cached behind a `OnceLock`,
    // so from a caller's side the answer is a process-wide constant that reads
    // and writes nothing reachable — `memory(none)` plus the four totality
    // columns.
    (
        host_sym::LLC_BYTES,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            // True of this helper and cheap to state, but *not* what buys the
            // hoist: the size test's call is emitted before the branch it
            // feeds, so LICM lifts it out of the loop on `memory(none)` alone —
            // verified by removing each in turn against
            // `axle_cli`'s `gather_prefetch_opt`. The attribute earns its place
            // as the standing permission for an emission that ever does put the
            // call under a branch, which is the shape `SDIV_MAGIC` is in.
            speculatable: true,
            // The load-bearing one. Without it the call stays in the block that
            // branches on it, and the guard costs a call per iteration.
            memory: MemoryEffect::None,
            ..STUB
        },
    ),
    // Exception state polling — never throws / always returns /
    // doesn't free anything observable.
    (
        sym::HAS_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            // Pure read of the thread-local exception slot.
            memory: MemoryEffect::ReadOnly,
            ..STUB
        },
    ),
    (
        sym::CURRENT_EXCEPTION_CLASS_ID,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            memory: MemoryEffect::ReadOnly,
            ..STUB
        },
    ),
    (
        sym::TAKE_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            // Reads the pending exception out of a thread-local and clears it,
            // returning the pointer. Takes no pointer and writes no caller memory.
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `axle_string_byte_len(ptr) -> i64` — O(1) load of a string's
    // `i64` length header at `ptr - 8`. A pure read of argument memory:
    // writes nothing, frees nothing, never throws (null → 0), always
    // returns. `readonly` lets LLVM CSE the repeated header loads a
    // `HashMap<string, V>` `get` issues (the seeded hash + the two
    // `__stringEquals` length reads) and hoist the loop-invariant one.
    (
        sym::STRING_BYTE_LEN,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::ReadOnly,
            ..STUB
        },
    ),
    // `axle_string_byte_at(ptr, i) -> i32` — bounds-checked byte read
    // (header length compare + conditional load). Same purity shape as
    // `STRING_BYTE_LEN`: writes nothing, frees nothing, never throws
    // (OOB → -1), always returns.
    (
        sym::STRING_BYTE_AT,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::ReadOnly,
            ..STUB
        },
    ),
    // `axle_string_char_count_prefix(ptr, byte_end) -> i32` — O(1) header
    // read plus a bounded scan over the (clamped) byte prefix. Same purity
    // shape as `STRING_BYTE_LEN`: writes nothing, frees nothing, never
    // throws, always returns (the scan is bounded by the string's own
    // length, so it terminates).
    (
        sym::STRING_CHAR_COUNT_PREFIX,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::ReadOnly,
            ..STUB
        },
    ),
    // `axle_unhandled_exception` aborts the process — never
    // returns and never unwinds (a strict subset of "doesn't
    // unwind").
    (
        sym::UNHANDLED_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::THROW,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::NATIVE_THROW,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // `axle_exception_free(ptr)` frees a caught exception object on a catch
    // handler's cold normal-completion edge. It DOES free — `nofree` stays OFF
    // so LLVM keeps it on the free/alias graph and never assumes the freed
    // object stays live. Never unwinds (panic = abort), always returns, and
    // sits on the exception path, so `cold`.
    (
        sym::EXCEPTION_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            cold: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    (
        sym::PANIC_MSG,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::PANIC_OOB,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::PANIC_NARROW,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // libc allocators — return a fresh, noalias pointer; never
    // unwind; never free anything the caller already holds.
    (
        sym::MALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            // `malloc(size)` — single size argument at index 0.
            allocsize: Some(AllocSizePlan::bytes(0)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_MALLOC),
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    (
        sym::CALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            // `calloc(nmemb, size)` — total = nmemb * size, so
            // ElemSize = arg 1 (size), NumElts = arg 0 (nmemb).
            allocsize: Some(AllocSizePlan::elements(0, 1)),
            allockind: Some(attr::names::ALLOCKIND_ZEROED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_MALLOC),
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `free` clearly DOES free memory — `nofree` stays off.
    (
        sym::FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // The huge tier's release. Unlike `sym::FREE`, LLVM knows nothing about
    // this name, so an absent row leaves it a full clobber of every location —
    // it would be assumed to write any global the caller holds. The body is a
    // null check and then either `munmap` on the argument's own mapping or
    // `libc::free` on it (the alignment of the pointer is the tier
    // discriminator), so it touches the argument's allocation and the
    // allocator's private bookkeeping, and nothing else a caller can name.
    //
    // `nofree` stays off, since freeing is the whole point.
    (
        sym::HUGE_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Axle-runtime aligned huge-page allocators — same allocator
    // semantics as libc malloc/calloc (fresh noalias pointer, no
    // unwind, no free of caller-visible memory). The `mmap` /
    // `munmap` trim path inside the runtime never observes
    // pointers held by the caller, so `nofree` is sound.
    (
        sym::HUGE_ALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            // `__axle_runtime_huge_alloc(size)` — single size arg.
            allocsize: Some(AllocSizePlan::bytes(0)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_HUGE),
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    (
        sym::HUGE_CALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            // `__axle_runtime_huge_calloc(nmemb, size)` — calloc shape.
            allocsize: Some(AllocSizePlan::elements(0, 1)),
            allockind: Some(attr::names::ALLOCKIND_ZEROED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_HUGE),
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `axle_shared_alloc` — refcounted-heap allocator. Returns a fresh,
    // noalias user pointer, so `returns_noalias` (plus the purity hints
    // `nounwind` / `nofree` / `willreturn`) is sound: two distinct calls
    // never alias, and the call reads/frees nothing observable.
    //
    // It carries NONE of the allocator-model columns (`allocsize` /
    // `allockind` / `alloc-family`) on purpose — this is the offset-return
    // invariant. The runtime allocates a 16-byte refcount header + payload
    // and hands back the **payload** pointer (`base + SHARED_HEADER_SIZE`),
    // so the returned pointer is NOT the base of its allocation. `allockind`
    // ("alloc") + `allocsize` tell LLVM's O2 allocator passes the return IS a
    // fresh allocation whose size they can model; a returned value with no
    // observed use then looks like a dead allocation they may elide — which
    // drops the constructor's init store into the payload → uninitialised
    // reads in every refcounted program at `-O≥2`. `returns_noalias` states
    // only "distinct from other pointers", which stays true and safe.
    (
        sym::SHARED_ALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `axle_arena_alloc_slow(size, cursor, base, end)` — slow path
    // for the inlined arena bump pointer. Behaves like malloc.
    (
        sym::ARENA_ALLOC_SLOW,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            allocsize: Some(AllocSizePlan::bytes(0)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_ARENA),
            // `argmem` because the out-parameters are real: the signature writes the
            // cursor / base / end / counts back through pointers the caller owns. A
            // summary of `inaccessiblemem` alone would be an under-claim, and an
            // under-claim is the direction that miscompiles.
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Refcount increment — atomic bump that never unwinds, frees
    // nothing the caller can observe, and always returns. NOT `nosync`
    // (it is an atomic op) and carries no return-position `noalias`
    // (returns no pointer).
    (
        sym::REFCOUNT_INCREMENT,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Refcount decrement — atomic, never unwinds, always returns.
    // `nofree` is intentionally OFF: the last-strong-drop path is the
    // one the caller then pairs with the destructor + `axle_shared_free`,
    // so the decrement sits on the free chain.
    (
        sym::REFCOUNT_DECREMENT,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Legacy non-inlined arena bump allocator — the unwind / free /
    // return hints mirror `ARENA_ALLOC_SLOW`, but the allocsize /
    // alloc-family / noalias tags are left off: the inlined fast path is
    // the malloc-like one LLVM reasons about, and the legacy entry is
    // conservative.
    (
        sym::ARENA_ALLOCATE,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // Both resets write the caller's cursor / base / end back through their
    // out-parameters and recycle chunks in allocator-private state. Neither
    // runs user code: the registered teardowns are drained by a separate call
    // (`axle_arena_run_finalizers_to`) emitted before the rewind, which is why
    // the rewind can be bounded and that one cannot.
    //
    // Arena reset recycles the chunk freelist — it DOES free, so
    // `nofree` stays off; it never unwinds and always returns.
    (
        sym::ARENA_RESET,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Arena mark snapshots the chunk / big-alloc counts and the bump
    // cursor the caller hands it. It allocates nothing and frees
    // nothing, never unwinds, and always returns.
    //
    // `inaccessiblemem: read` is exact: the signature is
    // `axle_arena_mark(cursor: i64) -> u64`, so it receives no pointer and
    // can reach no caller memory; the chunk / big-alloc counts it reads are
    // allocator-private thread-local state. In particular it cannot touch
    // `@axle_arena_cursor` — that global is `internal` and only this
    // module's inlined fast path names it, which is exactly why the mark
    // site loads it and passes the value across the FFI boundary. Without
    // the summary LLVM assumes a universal clobber and reloads the cursor
    // after every mark.
    (
        sym::ARENA_MARK,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMemRead,
            ..STUB
        },
    ),
    // ── Arena finalizers ──────────────────────────────────────────────
    // The three symbols the finalizing-object path uses. They shipped with no
    // catalogue row at all, which is not the same as a conservative one: an
    // absent row leaves them without even `nounwind`, so every registration in
    // a loop reads as a call that may unwind and clobber everything.
    //
    // `axle_arena_push_finalizer(ptr, dtor)` appends to an allocator-private
    // vector. It stores the pointer it is given without reading through it —
    // `inaccessiblemem` alone is therefore exact rather than merely safe.
    (
        sym::ARENA_PUSH_FINALIZER,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `axle_arena_finalizers_len() -> i64` — the registration count, read at a
    // scope's mark. Takes no pointer, reports on allocator-private state, and
    // writes nothing: the same shape as `ARENA_MARK`, and the same summary, so
    // the mark's other loads survive it.
    (
        sym::ARENA_FINALIZERS_LEN,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMemRead,
            ..STUB
        },
    ),
    // `axle_arena_run_finalizers_to(watermark)` — **deliberately unbounded**,
    // and the one row in the arena family that must be.
    //
    // It runs user destructors, so it reaches whatever they reach: a `drop()`
    // may write a global, free a heap object, close a handle. `nofree` is off
    // for the same reason. The rewind that follows it *is* bounded, and the
    // split between the two calls is what makes that bound honest — the
    // teardown that reaches user code and the reclaim that does not are
    // separate symbols precisely so each can state what it touches.
    (
        sym::ARENA_RUN_FINALIZERS_TO,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Rewinding to a mark releases every chunk and big allocation taken
    // since it — it DOES free, so `nofree` stays off, exactly as for
    // `ARENA_RESET`. It never unwinds and always returns.
    (
        sym::ARENA_RESET_TO_MARK,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Mutex lock may block indefinitely under contention, so it is NOT
    // `willreturn`; it synchronises, so NOT `nosync`. It still never
    // unwinds across the FFI boundary.
    (
        sym::MUTEX_LOCK,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Mutex unlock returns promptly and frees nothing observable. Like
    // lock, it synchronises (no `nosync`).
    (
        sym::MUTEX_UNLOCK,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // `__axle_now` reads the monotonic clock and returns; never unwinds,
    // frees nothing.
    (
        sym::NOW,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            // Reads the monotonic clock: no pointer in, nothing the caller can
            // name touched — so a load of a module global survives the call.
            //
            // **Read-WRITE, deliberately, on a function that only reads.** What
            // makes a clock a clock is that two calls differ, and a summary of
            // `read` alone invites folding them into one: the reported duration
            // becomes zero and every benchmark in the tree lies without a single
            // test going red. Claiming the write is an over-claim, which costs a
            // fold nobody wanted; the other direction costs the measurement.
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `__axle_exit` terminates the process — never returns, never
    // unwinds. Anything dominated by the call is dead.
    (
        sym::EXIT,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // ── Coroutine / async runtime family ──────────────────────────────
    // Under `panic = "abort"` no runtime helper can unwind, so the whole
    // family is `nounwind` (same invariant the exception / arena / refcount
    // rows rely on). Without it every `axle_coro_*` call is an unwind barrier
    // that forecloses folding the `axle_has_exception` poll across an await.
    //
    // `axle_spawn_args_alloc(size) -> ptr` — the per-connection coroutine
    // frame allocator (a `frame_pool` free-list pop, malloc on miss). Fresh,
    // distinct, uninitialised memory per call: the malloc-shape lets LLVM
    // DSE/SROA the frame's zero-init + field stores that no read observes.
    (
        sym::SPAWN_ARGS_ALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            allocsize: Some(AllocSizePlan::bytes(0)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_FRAME),
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // Frees a coroutine frame — `nofree` OFF; returns promptly.
    (
        sym::SPAWN_ARGS_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Registers a frame in the task table and returns a handle — reads the
    // frame arg, writes allocator-private table state, runs no user code,
    // always returns. `memory(argmem: readwrite, inaccessiblemem: readwrite)`
    // states it reaches no `other` memory (no caller global / heap it was not
    // handed), so a load of a caller global stays live across the create.
    // (`axle_coro_await` gets NO such summary — it drives resumed coroutines
    // that can touch `other` memory.)
    (
        sym::CORO_CREATE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Non-driving readiness peeks: an `i64` handle in, no caller-nameable
    // memory reached, only the allocator-private task table read, always
    // return. `memory(inaccessiblemem: read)` (like `axle_arena_mark`) keeps
    // the resume fn's frame-field loads live across every re-entry guard.
    (
        sym::FUTURE_IS_DONE,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMemRead,
            ..STUB
        },
    ),
    (
        sym::TASK_IS_ALIVE,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMemRead,
            ..STUB
        },
    ),
    // Drives the event loop until a dependency resolves — may park under
    // contention (NOT `willreturn`, like `axle_mutex_lock`) and drives user
    // code that frees (NOT `nofree`). Only the unwind fact is stampable.
    (
        sym::CORO_AWAIT,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::THREAD_AWAIT,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::FUTURE_WAIT_FOR,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Drops an unfinished future (frees the frame → `nofree` OFF); returns.
    (
        sym::FUTURE_CANCEL,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // `await all` join family — driving/allocating helpers that never unwind.
    (
        sym::JOIN_BEGIN,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::JOIN_STEP,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::JOIN_TAKE_RAW,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::JOIN_FINISH,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // `a + b` → `__stringConcat` allocates a fresh `AxleString` from two
    // read-only inputs: a distinct noalias pointer per call, never unwinds
    // (panic = abort), frees nothing observable, always returns. Declared via
    // the codegen runtime path under its mangled name, so it must be enrolled
    // here to earn the attributes its `__stringRepeat` / `__txtFormatDecimal`
    // neighbours already carry.
    (
        stdlib_text::STRING_CONCAT_MANGLED,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // A wide string interpolation (`"[${a}|${b}|${c}]"` — a flat `StringConcat`
    // of at least `limits::STRING_CONCAT_VARIADIC_MIN_PARTS` parts) lowers to a
    // single `axle_string_concat_n(parts, count)` that allocates one fresh `AxleString`
    // from the borrowed parts: a distinct noalias pointer per call, never
    // unwinds (panic = abort), frees nothing observable, always returns — the
    // exact producer shape of its binary sibling `__stringConcat` above.
    // Declared through the codegen runtime path (`declare_runtime_fn`), so
    // `apply` stamps this row. Without it the *more expensive* variadic path
    // would carry none of those attributes — not even `nounwind` — so a 3-part
    // concat would be pessimised harder than a 2-part one (an unwind barrier
    // that forecloses folding the post-call `axle_has_exception` poll, plus an
    // aliasing-opaque result buffer). Like `__stringConcat` it carries no
    // `allocsize`: the result size is the sum of the parts' lengths, not a
    // function of a single argument index.
    (
        sym::STRING_CONCAT_N,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // `axle_string_clone(ptr) -> ptr` — the cold fallback of the inlined
    // element acquisition (`builtins::string_clone`): a fresh `AxleString`
    // copied from a borrowed source, so the same producer shape as
    // `STRING_CONCAT_N`. Load-bearing here for a reason specific to that
    // site: the fast path's `malloc` result is `noalias`, and the two arms
    // meet in a φ — an unattributed shim makes the *merged* pointer
    // aliasing-opaque, which defeats the whole reason the copy was inlined.
    // No `allocsize`: the result size is the source's length, not an argument.
    (
        sym::STRING_CLONE,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // `s.repeat(n)` and the decimal formatter behind `i64ToString` each
    // allocate a fresh `AxleString` from read-only inputs — a distinct
    // noalias pointer per call, frees nothing observable, always returns.
    // Same producer shape as `__stringConcat`, but declared via the bodyless
    // *native* path (their purity is not analysed), so they carry only
    // `nounwind` upstream and earn the rest through `apply_if_native_producer`
    // (`native_producer: true`). Without it a dead `.repeat` / decimal temp
    // survives DSE.
    (
        stdlib_text::STRING_REPEAT_MANGLED,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            native_producer: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    (
        stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            native_producer: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
];

/// Identity row used to spell out partial table entries via
/// `..STUB`. Avoids the `RuntimeAttrSet { ..Default::default() }`
/// dance which `const` doesn't accept (Default isn't const-stable).
const STUB: RuntimeAttrSet = RuntimeAttrSet {
    nounwind: false,
    returns_noalias: false,
    nofree: false,
    nosync: false,
    willreturn: false,
    cold: false,
    speculatable: false,
    noinline: false,
    allocsize: None,
    allockind: None,
    alloc_family: None,
    // The conservative floor a row inherits until it states otherwise. It is
    // the safe direction — LLVM assumes the callee touches everything — and
    // the table's own test refuses to let a row keep it silently.
    memory: MemoryEffect::Unknown,
    native_producer: false,
};

/// Apply the catalogued attribute set for `symbol`. No-op when the
/// symbol is absent from [`CATALOG`].
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return Ok(());
    };
    apply_set(context, symbol, fn_val, set)
}

/// Apply the catalogued attribute set for `symbol` to a *native*
/// (`@link_name`) declaration, but only when the entry is a pure
/// `memory(read)` query. No-op for any other symbol.
///
/// Native FFI declarations carry no analysed body, so the sema purity
/// pass is silent on them and [`crate::hir_codegen::functions::declare`]
/// otherwise stamps only `nounwind`. The catalogue is the single source
/// of truth for the runtime queries whose effect IS known — this reads
/// the same table the `declare_runtime_fn` path uses.
///
/// The `MemoryEffect::ReadOnly` gate is deliberate: the allocator /
/// mutating rows (`malloc`, `calloc`, `free`, the arena / refcount
/// helpers) shape codegen-owned call sites through `allocsize` /
/// `alloc_family` / return-`noalias`, which are meaningful only where
/// codegen controls the exact ABI — never on a foreign binding. Gating on
/// the read-only summary leaves those bindings untouched (a pure reader
/// carries none of those allocation-shaping columns, so `apply_set` stamps
/// exactly the read-purity summary `nounwind` / `nofree` / `willreturn` /
/// `memory(read)`). The narrower location-axis summaries — e.g. the
/// `memory(inaccessiblemem: read)` of `axle_arena_mark` — are likewise
/// out: they describe a helper whose call sites codegen emits itself.
pub(in crate::hir_codegen) fn apply_if_readonly_query<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return Ok(());
    };
    if set.memory != MemoryEffect::ReadOnly {
        return Ok(());
    }
    apply_set(context, symbol, fn_val, set)
}

/// Stamp the producer attributes (`noalias` return / `nofree` /
/// `willreturn`) on a *native* (`@link_name`) stdlib string producer whose
/// linked symbol is a catalogued `native_producer` row. No-op for any other
/// symbol.
///
/// The counterpart of [`apply_if_readonly_query`] for the allocating side:
/// `__stringRepeat` / `__txtFormatDecimal` are bodyless native fns, so the
/// sema purity pass is silent and only `nounwind` is stamped upstream — yet
/// they allocate a fresh, distinct buffer and free nothing, exactly like the
/// codegen-emitted `__stringConcat`. The `native_producer` gate is the reason
/// the row is applied here and not through [`apply`]: it fires only for the
/// producer rows, so no allocator / driving row is ever re-shaped on a
/// foreign binding.
pub(in crate::hir_codegen) fn apply_if_native_producer<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return Ok(());
    };
    if !set.native_producer {
        return Ok(());
    }
    apply_set(context, symbol, fn_val, set)
}

fn apply_set<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
    set: RuntimeAttrSet,
) -> Result<(), CodegenError> {
    Ok(apply_fn_plan(context, fn_val, &set.plan(symbol))?)
}

impl RuntimeAttrSet {
    /// The row projected onto the kernel's attribute plan — the whole of
    /// what this symbol deserves, as one value.
    ///
    /// `symbol` is read for the one fact that is not a column:
    /// `noreturn` comes from `abi::never_returns`, not from a row of this
    /// table. Sema reads the same list — a `catch` handler whose only
    /// statement is `exit` ends the path it is written on, and nothing else
    /// can tell that handler from one that forgets to yield a value. Two
    /// lists of one fact drift, and this one would drift between a
    /// diagnostic and an optimisation.
    fn plan(self, symbol: &str) -> FnAttrPlan {
        FnAttrPlan {
            fn_attrs: self.fn_attrs(symbol),
            // The map onto the kernel spec owns the skip-the-default policy:
            // an effect that equals LLVM's implicit full read-write answers
            // `None`, so no redundant `memory(...)` is planned.
            memory: attr::api::memory_effect_spec(self.memory),
            allocsize: self.allocsize,
            strings: self.strings(),
            ret: self.return_plan(),
            ..Default::default()
        }
    }

    /// The zero-payload function attributes the row states.
    ///
    /// Written as a table of `(condition, attribute)` pairs rather than a
    /// chain of `if`s: a column added to the struct is a row added here, so
    /// the two lists stay the same length by construction.
    fn fn_attrs(self, symbol: &str) -> Vec<AttrKind> {
        [
            (self.nounwind, AttrKind::Nounwind),
            (never_returns(symbol), AttrKind::Noreturn),
            (self.nofree, AttrKind::Nofree),
            (self.nosync, AttrKind::Nosync),
            (self.willreturn, AttrKind::Willreturn),
            (self.cold, AttrKind::Cold),
            (self.speculatable, AttrKind::Speculatable),
            (self.noinline, AttrKind::Noinline),
        ]
        .into_iter()
        .filter(|(holds, _)| *holds)
        .map(|(_, kind)| kind)
        .collect()
    }

    /// The two allocator-shaping string attributes, when the row carries them.
    fn strings(self) -> Vec<(String, String)> {
        [
            (attr::names::FN_ALLOCKIND, self.allockind),
            (attr::names::FN_ALLOC_FAMILY, self.alloc_family),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|v| (key.to_string(), v.to_string())))
        .collect()
    }

    /// The return position: `noalias` or nothing. A runtime helper promises
    /// no byte count — `dereferenceable` is the user-function path's, where a
    /// class layout backs the claim.
    fn return_plan(self) -> ReturnAttrPlan {
        ReturnAttrPlan {
            attrs: if self.returns_noalias {
                vec![AttrKind::Noalias]
            } else {
                Vec::new()
            },
            dereferenceable: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_are_unique() {
        let mut seen: Vec<&str> = Vec::new();
        for (s, _) in CATALOG {
            assert!(!seen.contains(s), "duplicate catalog entry for {}", s);
            seen.push(s);
        }
    }

    #[test]
    fn allocators_carry_returns_noalias() {
        let m = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::MALLOC)
            .map(|(_, a)| *a)
            .expect("malloc in catalog");
        assert!(m.returns_noalias);
        let c = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::CALLOC)
            .map(|(_, a)| *a)
            .expect("calloc in catalog");
        assert!(c.returns_noalias);
    }

    #[test]
    fn unhandled_is_noreturn() {
        let u = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::UNHANDLED_EXCEPTION)
            .map(|(_, a)| *a)
            .expect("unhandled in catalog");
        assert!(never_returns(sym::UNHANDLED_EXCEPTION));
        assert!(u.nounwind);
    }

    /// Every allocator entry carries `allocsize` so LLVM can
    /// reason about the returned buffer's size at the call site
    /// without re-deriving from the allocator body. Locks the
    /// invariant : a new allocator-shaped entry that forgets the
    /// flag fails this test.
    #[test]
    fn allocators_carry_allocsize() {
        // `SHARED_ALLOC` is deliberately absent: it returns a payload
        // pointer offset past its allocation base, so it carries NO
        // `allocsize` (see `shared_alloc_carries_only_returns_noalias`).
        let malloc_shape = AllocSizePlan::bytes(0);
        let calloc_shape = AllocSizePlan::elements(0, 1);
        let allocators = [
            (sym::MALLOC, malloc_shape),
            (sym::CALLOC, calloc_shape),
            (sym::HUGE_ALLOC, malloc_shape),
            (sym::HUGE_CALLOC, calloc_shape),
            (sym::ARENA_ALLOC_SLOW, malloc_shape),
        ];
        for (name, expected) in allocators {
            let entry = CATALOG
                .iter()
                .find(|(s, _)| *s == name)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalog missing entry for {}", name));
            assert_eq!(
                entry.allocsize,
                Some(expected),
                "{} must carry allocsize({:?})",
                name,
                expected
            );
        }
    }

    /// `alloc-family` partitions the allocator graph so LLVM
    /// knows e.g. `axle_shared_alloc` returns can't be freed
    /// through `free`, and `__axle_runtime_huge_alloc` returns
    /// can't be `axle_shared_free`'d. Lock the partition here so
    /// a future allocator added to the wrong family fails the
    /// test instead of producing silently-incorrect aliasing
    /// assumptions downstream.
    #[test]
    fn allocators_carry_alloc_family() {
        // `SHARED_ALLOC` is deliberately absent: an `alloc-family` tag comes
        // with the allocator model it must NOT carry (offset return).
        let by_family = [
            (attr::names::ALLOC_FAMILY_MALLOC, sym::MALLOC),
            (attr::names::ALLOC_FAMILY_MALLOC, sym::CALLOC),
            (attr::names::ALLOC_FAMILY_AXLE_HUGE, sym::HUGE_ALLOC),
            (attr::names::ALLOC_FAMILY_AXLE_HUGE, sym::HUGE_CALLOC),
            (attr::names::ALLOC_FAMILY_AXLE_ARENA, sym::ARENA_ALLOC_SLOW),
        ];
        for (family, name) in by_family {
            let entry = CATALOG
                .iter()
                .find(|(s, _)| *s == name)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalog missing entry for {}", name));
            assert_eq!(
                entry.alloc_family,
                Some(family),
                "{} must carry alloc-family={:?}",
                name,
                family
            );
        }
    }

    /// Every exception / abort path is cold — LLVM can then keep
    /// the bodies off the hot icache lines. Regression-locked here
    /// so a future entry that mirrors one of these helpers can't
    /// silently drop the flag.
    #[test]
    fn exception_paths_are_cold() {
        for s in &[
            sym::UNHANDLED_EXCEPTION,
            sym::THROW,
            sym::NATIVE_THROW,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
        ] {
            let entry = CATALOG
                .iter()
                .find(|(name, _)| name == s)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalog missing entry for {}", s));
            assert!(entry.cold, "{} must carry the `cold` attribute", s);
        }
    }

    /// Exception-state pollers stamp `readonly`.
    #[test]
    fn exception_pollers_are_readonly() {
        for s in &[sym::HAS_EXCEPTION, sym::CURRENT_EXCEPTION_CLASS_ID] {
            let entry = CATALOG
                .iter()
                .find(|(name, _)| name == s)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalog missing entry for {}", s));
            assert_eq!(
                entry.memory,
                MemoryEffect::ReadOnly,
                "{} must carry memory(read)",
                s
            );
        }
    }

    /// `axle_string_byte_len` is a pure O(1) header read — `readonly`,
    /// `willreturn`, `nofree`, `nounwind`, and no allocation-shaping
    /// column (it returns an `i64`, not a fresh pointer). Locks the row
    /// so the string-benchmark CSE lever can't silently regress.
    #[test]
    fn string_byte_len_is_a_readonly_query() {
        let e = entry(sym::STRING_BYTE_LEN);
        assert_eq!(e.memory, MemoryEffect::ReadOnly, "byte_len is a pure read");
        assert!(e.willreturn, "byte_len is straight-line, always returns");
        assert!(e.nofree, "byte_len frees nothing");
        assert!(e.nounwind, "byte_len never unwinds");
        assert!(!e.returns_noalias, "byte_len returns an i64, not a pointer");
        assert!(e.allocsize.is_none(), "byte_len is not an allocator");
        assert!(e.alloc_family.is_none(), "byte_len is not an allocator");
    }

    /// `axle_string_byte_at` / `axle_string_char_count_prefix` are pure
    /// reads over a string's header + payload — `readonly`, `willreturn`,
    /// `nofree`, `nounwind`, and no allocation-shaping column, exactly
    /// like `axle_string_byte_len`. Locks the rows so the CSE lever the
    /// stdlib's `.byteAt` / `.length` hot paths rely on can't silently
    /// regress.
    #[test]
    fn string_byte_at_and_char_count_prefix_are_readonly_queries() {
        for s in &[sym::STRING_BYTE_AT, sym::STRING_CHAR_COUNT_PREFIX] {
            let e = entry(s);
            assert_eq!(e.memory, MemoryEffect::ReadOnly, "{s} is a pure read");
            assert!(e.willreturn, "{s} is straight-line, always returns");
            assert!(e.nofree, "{s} frees nothing");
            assert!(e.nounwind, "{s} never unwinds");
            assert!(!e.returns_noalias, "{s} returns an i32, not a pointer");
            assert!(e.allocsize.is_none(), "{s} is not an allocator");
            assert!(e.alloc_family.is_none(), "{s} is not an allocator");
        }
    }

    /// `axle_arena_mark(cursor: i64) -> u64` takes no pointer and reads
    /// only allocator-private thread-local counters, so its summary is
    /// `memory(inaccessiblemem: read)` — strictly narrower than
    /// `ReadOnly`, which would still let the call read (and therefore
    /// force a reload of) the caller's `@axle_arena_cursor`. Locks the
    /// row: widening it back to `ReadOnly`/`None` reintroduces a
    /// redundant cursor load after every mark site.
    #[test]
    fn arena_mark_reads_only_inaccessible_memory() {
        let e = entry(sym::ARENA_MARK);
        assert_eq!(e.memory, MemoryEffect::InaccessibleMemRead);
        assert!(e.nofree, "the mark only reads counters");
        assert!(e.willreturn, "the mark is straight-line");
        assert!(e.allocsize.is_none(), "the mark is not an allocator");
    }

    /// The rewinding / bump-allocating arena helpers write allocator state
    /// the mark only observes, so neither may inherit the mark's read-only
    /// location summary.
    #[test]
    fn arena_mutators_carry_no_read_only_memory_summary() {
        for s in &[
            sym::ARENA_RESET_TO_MARK,
            sym::ARENA_RESET,
            sym::ARENA_ALLOC_SLOW,
        ] {
            let e = entry(s);
            assert_ne!(e.memory, MemoryEffect::InaccessibleMemRead, "{s}");
            assert_ne!(e.memory, MemoryEffect::ReadOnly, "{s}");
        }
    }

    /// The native-binding gate only fires for `readonly` rows, so the
    /// `malloc` / `calloc` / `free` libc bindings (also `@link_name`
    /// native fns) are never re-shaped through this path.
    #[test]
    fn readonly_query_gate_skips_allocators_and_free() {
        for s in &[sym::MALLOC, sym::CALLOC, sym::FREE] {
            let e = entry(s);
            assert_ne!(
                e.memory,
                MemoryEffect::ReadOnly,
                "{s} is not a readonly query — the native gate must skip it"
            );
        }
    }

    #[test]
    fn free_does_not_carry_nofree() {
        let f = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::FREE)
            .map(|(_, a)| *a)
            .expect("free in catalog");
        assert!(!f.nofree, "free must NOT carry nofree");
    }

    fn entry(name: &str) -> RuntimeAttrSet {
        CATALOG
            .iter()
            .find(|(s, _)| *s == name)
            .map(|(_, a)| *a)
            .unwrap_or_else(|| panic!("catalog missing entry for {name}"))
    }

    /// Every Axle runtime helper in the catalog is `nounwind` — a panic
    /// across the FFI boundary is a runtime invariant violation, so LLVM
    /// may elide unwind tables and fold across these calls.
    #[test]
    fn refcount_arena_mutex_clock_are_nounwind() {
        for s in &[
            sym::REFCOUNT_INCREMENT,
            sym::REFCOUNT_DECREMENT,
            sym::ARENA_ALLOCATE,
            sym::ARENA_RESET,
            sym::ARENA_MARK,
            sym::ARENA_RESET_TO_MARK,
            sym::MUTEX_LOCK,
            sym::MUTEX_UNLOCK,
            sym::NOW,
            sym::EXIT,
        ] {
            assert!(entry(s).nounwind, "{s} must carry nounwind");
        }
    }

    /// `nofree` is OFF for the helpers that free (or sit on the free
    /// chain): `refcount_decrement` (last-drop → dtor + shared_free),
    /// `arena_reset` (recycles every chunk) and `arena_reset_to_mark`
    /// (recycles the chunks taken since the mark).
    #[test]
    fn freeing_helpers_omit_nofree() {
        assert!(!entry(sym::REFCOUNT_DECREMENT).nofree);
        assert!(!entry(sym::ARENA_RESET).nofree);
        assert!(!entry(sym::ARENA_RESET_TO_MARK).nofree);
        // The mark only reads the allocator's counters.
        assert!(entry(sym::ARENA_MARK).nofree);
        // …while the non-freeing ones keep it.
        assert!(entry(sym::REFCOUNT_INCREMENT).nofree);
        assert!(entry(sym::MUTEX_UNLOCK).nofree);
    }

    /// The whole coroutine / async family is `nounwind` (panic = abort), so
    /// LLVM stops treating every await as an unwind barrier. Locks the row set
    /// the async server's IR depends on.
    #[test]
    fn coro_family_is_nounwind() {
        for s in &[
            sym::SPAWN_ARGS_ALLOC,
            sym::SPAWN_ARGS_FREE,
            sym::CORO_CREATE,
            sym::CORO_AWAIT,
            sym::THREAD_AWAIT,
            sym::FUTURE_IS_DONE,
            sym::TASK_IS_ALIVE,
            sym::FUTURE_WAIT_FOR,
            sym::FUTURE_CANCEL,
            sym::JOIN_BEGIN,
            sym::JOIN_STEP,
            sym::JOIN_TAKE_RAW,
            sym::JOIN_FINISH,
        ] {
            assert!(entry(s).nounwind, "{s} must carry nounwind");
        }
    }

    /// The frame allocator is malloc-shaped and the readiness peeks read only
    /// inaccessible memory — the two facts that let LLVM DSE the fresh frame
    /// and keep frame-field loads live across each re-entry guard.
    #[test]
    fn spawn_alloc_is_malloc_shaped_and_peeks_read_inaccessible() {
        let a = entry(sym::SPAWN_ARGS_ALLOC);
        assert!(a.returns_noalias, "a fresh frame is noalias");
        assert_eq!(a.allocsize, Some(AllocSizePlan::bytes(0)), "size arg 0");
        assert_eq!(a.alloc_family, Some(attr::names::ALLOC_FAMILY_AXLE_FRAME));
        assert!(!entry(sym::SPAWN_ARGS_FREE).nofree, "free frees the frame");
        for s in &[sym::FUTURE_IS_DONE, sym::TASK_IS_ALIVE] {
            let e = entry(s);
            assert_eq!(e.memory, MemoryEffect::InaccessibleMemRead, "{s}");
            assert!(e.willreturn && e.nofree, "{s} is a non-driving peek");
        }
    }

    /// `axle_coro_create` reaches no `other` memory (it registers a frame,
    /// runs no user code), so it carries the argmem+inaccessible read-write
    /// summary; `axle_coro_await` carries NO memory summary — bounding it
    /// would let LLVM forward a caller global across a suspension a resumed
    /// coroutine mutated (a miscompile).
    #[test]
    fn coro_create_bounds_memory_await_does_not() {
        assert_eq!(
            entry(sym::CORO_CREATE).memory,
            MemoryEffect::ArgAndInaccessibleMem,
            "create registers a frame and reaches no other memory"
        );
        assert_eq!(
            entry(sym::CORO_AWAIT).memory,
            MemoryEffect::Unknown,
            "await drives resumed user code — its memory effect is unbounded"
        );
    }

    /// The two native string producers carry the `native_producer` gate and
    /// the producer columns, but no `memory` summary (they are absent from
    /// the read-only gate). `__stringConcat` is codegen-emitted, so it is a
    /// producer WITHOUT the native gate.
    #[test]
    fn native_string_producers_carry_producer_columns() {
        for s in &[
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ] {
            let e = entry(s);
            assert!(e.native_producer, "{s} is a native-path producer");
            assert!(e.returns_noalias, "{s} returns a fresh buffer");
            assert!(e.nofree, "{s} frees nothing observable");
            assert!(
                e.willreturn && e.nounwind,
                "{s} always returns, never unwinds"
            );
            assert_eq!(
                e.memory,
                MemoryEffect::ArgAndInaccessibleMem,
                "{s} reads its sources and allocates, reaching no caller global"
            );
        }
        assert!(
            !entry(stdlib_text::STRING_CONCAT_MANGLED).native_producer,
            "concat is codegen-emitted, not a native-path producer"
        );
    }

    /// The variadic `axle_string_concat_n` allocator carries the SAME producer
    /// attributes as its binary sibling `__stringConcat`, so a flat 3+-part
    /// concat is not pessimised harder than a 2-part one. Locks the parity: a
    /// future edit that drops one side's `nounwind` / `noalias` / `nofree` /
    /// `willreturn` fails here. Neither carries an `allocsize` hint (the result
    /// size is the sum of the parts' lengths, not a single-argument function).
    #[test]
    fn variadic_concat_matches_binary_concat_producer_shape() {
        let n = entry(sym::STRING_CONCAT_N);
        let binary = entry(stdlib_text::STRING_CONCAT_MANGLED);
        assert!(
            n.nounwind && n.returns_noalias && n.nofree && n.willreturn,
            "concat_n must carry the full producer set"
        );
        assert_eq!(n.nounwind, binary.nounwind, "nounwind parity");
        assert_eq!(n.returns_noalias, binary.returns_noalias, "noalias parity");
        assert_eq!(n.nofree, binary.nofree, "nofree parity");
        assert_eq!(n.willreturn, binary.willreturn, "willreturn parity");
        assert!(
            n.allocsize.is_none(),
            "concat_n size is a sum, no allocsize"
        );
        assert!(binary.allocsize.is_none(), "binary concat has no allocsize");
    }

    /// A blocking lock is not `willreturn`; `__axle_exit` is `noreturn`.
    #[test]
    fn lock_not_willreturn_exit_noreturn() {
        assert!(!entry(sym::MUTEX_LOCK).willreturn, "lock can block forever");
        assert!(never_returns(sym::EXIT));
        // None of these synchronising / blocking helpers claim nosync.
        assert!(!entry(sym::MUTEX_LOCK).nosync);
        assert!(!entry(sym::REFCOUNT_INCREMENT).nosync);
    }

    // ───────────────────────────── golden matrix ─────────────────────────────
    //
    // A hand-maintained mirror of every `CATALOG` row's EXACT attribute set.
    // Independent second source: a wrong attribute flipped on any row — or a
    // reintroduction of the allocator model on `SHARED_ALLOC` — fails here
    // instead of shipping as an IR-corruption bug with no diagnostic.

    /// The exact base-pointer allocator set: the symbols whose returned
    /// pointer IS the base of their allocation, so LLVM may model them as
    /// allocations (`allocsize` + `allockind` + `alloc-family`).
    /// `SHARED_ALLOC` is NOT here — it returns a payload pointer offset past
    /// its base (the -O2 miscompile this whole file guards).
    const ALLOCATOR_MODEL_SYMBOLS: &[&str] = &[
        sym::MALLOC,
        sym::CALLOC,
        sym::HUGE_ALLOC,
        sym::HUGE_CALLOC,
        sym::ARENA_ALLOC_SLOW,
        sym::SPAWN_ARGS_ALLOC,
    ];

    /// Compare a catalogued row against its expected column set, field by
    /// field (`RuntimeAttrSet` has no `PartialEq`, and a per-field failure
    /// message names the offending column).
    fn assert_exact(name: &str, exp: RuntimeAttrSet) {
        let got = entry(name);
        assert_eq!(got.nounwind, exp.nounwind, "{name}: nounwind");
        assert_eq!(
            got.returns_noalias, exp.returns_noalias,
            "{name}: returns_noalias"
        );
        assert_eq!(got.nofree, exp.nofree, "{name}: nofree");
        assert_eq!(got.nosync, exp.nosync, "{name}: nosync");
        assert_eq!(got.willreturn, exp.willreturn, "{name}: willreturn");
        assert_eq!(got.cold, exp.cold, "{name}: cold");
        // These two are the pair that decides whether a call may leave the
        // block it was emitted in. A wrong `speculatable` lets LLVM run a
        // guarded call unguarded; a wrong `noinline` sinks a helper's own loop
        // into the caller's hot one. Both are silent, so both are compared.
        assert_eq!(got.speculatable, exp.speculatable, "{name}: speculatable");
        assert_eq!(got.noinline, exp.noinline, "{name}: noinline");
        assert_eq!(got.allocsize, exp.allocsize, "{name}: allocsize");
        assert_eq!(got.allockind, exp.allockind, "{name}: allockind");
        assert_eq!(got.alloc_family, exp.alloc_family, "{name}: alloc_family");
        assert_eq!(got.memory, exp.memory, "{name}: memory");
        assert_eq!(
            got.native_producer, exp.native_producer,
            "{name}: native_producer"
        );
    }

    /// The complete golden matrix. Every `CATALOG` row is mirrored exactly
    /// once; the final length assertion forces a new catalog row to be added
    /// here (and thus consciously attributed) before it can land.
    #[test]
    fn catalog_matches_golden_attribute_matrix_exactly() {
        let uninit = attr::names::ALLOCKIND_UNINITIALIZED;
        let zeroed = attr::names::ALLOCKIND_ZEROED;
        let fam_malloc = attr::names::ALLOC_FAMILY_MALLOC;
        let fam_huge = attr::names::ALLOC_FAMILY_AXLE_HUGE;
        let fam_arena = attr::names::ALLOC_FAMILY_AXLE_ARENA;
        let fam_frame = attr::names::ALLOC_FAMILY_AXLE_FRAME;
        let ro = MemoryEffect::ReadOnly;
        let inacc = MemoryEffect::InaccessibleMemRead;
        let readnone = MemoryEffect::None;
        // The two summaries the allocator / release families carry. `alloc`
        // is LLVM's own shape for a malloc-like callee: the storage it hands
        // out is memory no caller could name before the call. `argpriv` adds
        // the pointer arguments a release or an out-parameter writer touches.
        let alloc = MemoryEffect::InaccessibleMem;
        let argpriv = MemoryEffect::ArgAndInaccessibleMem;
        // The same LLVM summary read as a claim about state rather than about
        // storage: runtime-private memory, written as well as read, and no
        // block handed out. `__axle_now` carries it so two clock reads cannot
        // fold into one.
        let inacc_rw = MemoryEffect::InaccessibleMem;
        let unbounded = MemoryEffect::Unknown;

        let golden: &[(&str, RuntimeAttrSet)] = &[
            // Loop-invariant division magic prep — a pure integer transform
            // (`memory(none)`), hoisted by LICM.
            (
                sym::SDIV_MAGIC,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    speculatable: true,
                    noinline: true,
                    memory: readnone,
                    ..STUB
                },
            ),
            // Host last-level cache size — a cached constant from the caller's
            // side, hoistable out of the loop its size test guards.
            (
                host_sym::LLC_BYTES,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    speculatable: true,
                    memory: readnone,
                    ..STUB
                },
            ),
            // Exception-state pollers — pure reads of the TLS slot.
            (
                sym::HAS_EXCEPTION,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::CURRENT_EXCEPTION_CLASS_ID,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::TAKE_EXCEPTION,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            // O(1) / bounded string header reads.
            (
                sym::STRING_BYTE_LEN,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::STRING_BYTE_AT,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::STRING_CHAR_COUNT_PREFIX,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            // Abort / throw / panic paths.
            (
                sym::UNHANDLED_EXCEPTION,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::THROW,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::NATIVE_THROW,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::EXCEPTION_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    cold: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::PANIC_MSG,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::PANIC_OOB,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::PANIC_NARROW,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // libc base-pointer allocators.
            (
                sym::MALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_malloc),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::CALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::elements(0, 1)),
                    allockind: Some(zeroed),
                    alloc_family: Some(fam_malloc),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            // The huge tier's release. `sym::FREE` needs no `memory` because
            // LLVM knows that name; this one it does not, so an absent summary
            // leaves it a full clobber of every location.
            (
                sym::HUGE_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: MemoryEffect::ArgAndInaccessibleMem,
                    ..STUB
                },
            ),
            // Huge-page base-pointer allocators.
            (
                sym::HUGE_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_huge),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::HUGE_CALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::elements(0, 1)),
                    allockind: Some(zeroed),
                    alloc_family: Some(fam_huge),
                    memory: alloc,
                    ..STUB
                },
            ),
            // The offset-return allocator — noalias ONLY, no allocator model.
            (
                sym::SHARED_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_ALLOC_SLOW,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_arena),
                    memory: argpriv,
                    ..STUB
                },
            ),
            // Refcount atomics.
            (
                sym::REFCOUNT_INCREMENT,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::REFCOUNT_DECREMENT,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // Arena helpers.
            (
                sym::ARENA_ALLOCATE,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_RESET,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::ARENA_MARK,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_RESET_TO_MARK,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            // Arena finalizers: the registration, the watermark read, and the
            // drain. Only the drain runs user code, and it is the only one of
            // the three that cannot be bounded.
            (
                sym::ARENA_PUSH_FINALIZER,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_FINALIZERS_LEN,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_RUN_FINALIZERS_TO,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // Mutex / clock / exit.
            (
                sym::MUTEX_LOCK,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::MUTEX_UNLOCK,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::NOW,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc_rw,
                    ..STUB
                },
            ),
            (
                sym::EXIT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // Coroutine / async family.
            (
                sym::SPAWN_ARGS_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_frame),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::SPAWN_ARGS_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::CORO_CREATE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: MemoryEffect::ArgAndInaccessibleMem,
                    ..STUB
                },
            ),
            (
                sym::FUTURE_IS_DONE,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc,
                    ..STUB
                },
            ),
            (
                sym::TASK_IS_ALIVE,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc,
                    ..STUB
                },
            ),
            (
                sym::CORO_AWAIT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::THREAD_AWAIT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::FUTURE_WAIT_FOR,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::FUTURE_CANCEL,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_BEGIN,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_STEP,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_TAKE_RAW,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_FINISH,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // String producers — fresh noalias buffer, no allocator model
            // (the result size is a sum of the inputs, not a single arg).
            (
                stdlib_text::STRING_CONCAT_MANGLED,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::STRING_CONCAT_N,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::STRING_CLONE,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                stdlib_text::STRING_REPEAT_MANGLED,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    native_producer: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    native_producer: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
        ];

        for (name, exp) in golden {
            assert_exact(name, *exp);
        }
        assert_eq!(
            golden.len(),
            CATALOG.len(),
            "every CATALOG row must be mirrored exactly once in the golden \
             matrix — a new row was added without a conscious attribute set"
        );
    }

    /// **The class-of-bug lock.** The allocator model (`allocsize` +
    /// `allockind` + `alloc-family`) may be carried by EXACTLY the
    /// base-pointer allocators and no other symbol. Re-adding it to
    /// `SHARED_ALLOC` (or to any future offset-returning allocator) reddens
    /// this test — the -O2 miscompile cannot silently return.
    #[test]
    fn allocator_model_is_carried_by_exactly_the_base_pointer_allocators() {
        for (name, set) in CATALOG {
            let has_model = set.allocsize.is_some();
            let expected = ALLOCATOR_MODEL_SYMBOLS.contains(name);
            assert_eq!(
                has_model, expected,
                "{name}: allocator model presence must match the base-pointer set"
            );
        }
    }

    /// The three allocator-model columns always travel as a unit: a row with
    /// `allocsize` but no `alloc-family` (or vice versa) is a half-model LLVM
    /// reads inconsistently. Locks that no one adds one column without the
    /// others.
    #[test]
    fn allocator_model_columns_are_all_present_or_all_absent() {
        for (name, set) in CATALOG {
            let a = set.allocsize.is_some();
            let k = set.allockind.is_some();
            let f = set.alloc_family.is_some();
            assert_eq!(a, k, "{name}: allocsize vs allockind must agree");
            assert_eq!(k, f, "{name}: allockind vs alloc-family must agree");
        }
    }

    /// `SHARED_ALLOC` carries `returns_noalias` and the purity hints, and
    /// NONE of the allocator-model columns — the offset-return invariant, the
    /// exact fix for the -O2 miscompile.
    #[test]
    fn shared_alloc_carries_only_returns_noalias_no_allocator_model() {
        let e = entry(sym::SHARED_ALLOC);
        assert!(e.returns_noalias, "a fresh shared pointer is noalias");
        assert!(e.nounwind && e.nofree && e.willreturn, "purity hints stay");
        assert!(
            e.allocsize.is_none(),
            "NO allocsize — the returned pointer is not the allocation base"
        );
        assert!(
            e.allockind.is_none(),
            "NO allockind — not a modellable alloc"
        );
        assert!(
            e.alloc_family.is_none(),
            "NO alloc-family — an offset return joins no free-pairing family"
        );
        assert_eq!(
            e.memory,
            MemoryEffect::InaccessibleMem,
            "the offset return bars the allocator MODEL, not the memory summary: the block is storage no caller could name before the call"
        );
    }

    /// The malloc-shape base allocators return uninitialised memory sized by a
    /// single argument.
    #[test]
    fn malloc_shape_allocators_are_uninitialized_single_arg() {
        for s in &[sym::MALLOC, sym::HUGE_ALLOC, sym::ARENA_ALLOC_SLOW] {
            let e = entry(s);
            assert_eq!(
                e.allocsize,
                Some(AllocSizePlan::bytes(0)),
                "{s}: single size arg"
            );
            assert_eq!(
                e.allockind,
                Some(attr::names::ALLOCKIND_UNINITIALIZED),
                "{s}: uninitialised"
            );
        }
        // The frame allocator is malloc-shaped too.
        let frame = entry(sym::SPAWN_ARGS_ALLOC);
        assert_eq!(frame.allocsize, Some(AllocSizePlan::bytes(0)));
        assert_eq!(frame.allockind, Some(attr::names::ALLOCKIND_UNINITIALIZED));
    }

    /// The calloc-shape base allocators return zeroed memory sized by
    /// `elt = arg1`, `num = arg0` — the two indices are DISTINCT (an inversion
    /// would compute the wrong buffer size).
    #[test]
    fn calloc_shape_allocators_are_zeroed_two_arg() {
        for s in &[sym::CALLOC, sym::HUGE_CALLOC] {
            let e = entry(s);
            assert_eq!(
                e.allocsize,
                Some(AllocSizePlan::elements(0, 1)),
                "{s}: (elt=1, num=0)"
            );
            assert_eq!(
                e.allockind,
                Some(attr::names::ALLOCKIND_ZEROED),
                "{s}: zeroed"
            );
            let alloc = e.allocsize.expect("calloc-shape has allocsize");
            assert_ne!(
                Some(alloc.elt_size_arg),
                alloc.num_elts_arg,
                "{s}: elt and num indices must differ"
            );
        }
    }

    /// `alloc-family` partitions the allocator graph into exactly the intended
    /// alloc/free pairing groups: the libc `malloc`/`calloc` pair, the huge-page
    /// `huge_alloc`/`huge_calloc` pair, and one single-allocator family each for
    /// arena and frame. Crucially `axle_shared` has NO members — `SHARED_ALLOC`
    /// dropped its family with the rest of the allocator model. A future
    /// allocator landing in the wrong family (or re-adding `axle_shared`)
    /// reddens here.
    #[test]
    fn alloc_family_partition_is_exactly_the_intended_groups() {
        use std::collections::HashMap;
        let mut by_family: HashMap<&str, Vec<&str>> = HashMap::new();
        for (name, set) in CATALOG {
            if let Some(fam) = set.alloc_family {
                by_family.entry(fam).or_default().push(name);
            }
        }
        let mut group = |fam: &str| {
            let mut members = by_family
                .remove(fam)
                .unwrap_or_else(|| panic!("family {fam} must be present"));
            members.sort_unstable();
            members
        };
        assert_eq!(
            group(attr::names::ALLOC_FAMILY_MALLOC),
            {
                let mut e = vec![sym::CALLOC, sym::MALLOC];
                e.sort_unstable();
                e
            },
            "malloc family is exactly malloc + calloc"
        );
        assert_eq!(
            group(attr::names::ALLOC_FAMILY_AXLE_HUGE),
            {
                let mut e = vec![sym::HUGE_ALLOC, sym::HUGE_CALLOC];
                e.sort_unstable();
                e
            },
            "huge family is exactly huge_alloc + huge_calloc"
        );
        assert_eq!(
            group(attr::names::ALLOC_FAMILY_AXLE_ARENA),
            vec![sym::ARENA_ALLOC_SLOW],
            "arena family holds only the slow-path allocator"
        );
        assert_eq!(
            group(attr::names::ALLOC_FAMILY_AXLE_FRAME),
            vec![sym::SPAWN_ARGS_ALLOC],
            "frame family holds only the spawn-args allocator"
        );
        // The offset-return allocator's family must be entirely absent. The
        // `"axle_shared"` family tag is retired with the SHARED_ALLOC model, so
        // this asserts on the literal rather than the (now dead) constant.
        assert!(
            !by_family.contains_key("axle_shared"),
            "axle_shared must have NO members — SHARED_ALLOC carries no family"
        );
        assert!(
            by_family.is_empty(),
            "no unexpected alloc-family remains: {by_family:?}"
        );
    }

    /// The named `allockind` / `alloc-family` constants hold their exact LLVM
    /// spellings — a rename that silently diverged from the runtime's
    /// free-pairing tags would corrupt LLVM's alloc/free reasoning.
    #[test]
    fn allockind_and_family_constants_have_exact_spellings() {
        assert_eq!(attr::names::ALLOCKIND_UNINITIALIZED, "alloc,uninitialized");
        assert_eq!(attr::names::ALLOCKIND_ZEROED, "alloc,zeroed");
        assert_eq!(attr::names::ALLOC_FAMILY_MALLOC, "malloc");
        assert_eq!(attr::names::ALLOC_FAMILY_AXLE_HUGE, "axle_huge");
        // `ALLOC_FAMILY_AXLE_SHARED` is intentionally NOT asserted: no
        // allocator carries the `axle_shared` family anymore (the offset-return
        // fix), so the constant is dead and slated for removal.
        assert_eq!(attr::names::ALLOC_FAMILY_AXLE_ARENA, "axle_arena");
        assert_eq!(attr::names::ALLOC_FAMILY_AXLE_FRAME, "axle_frame");
        // Every catalogued allockind is one of the two known spellings.
        for (name, set) in CATALOG {
            if let Some(k) = set.allockind {
                assert!(
                    k == attr::names::ALLOCKIND_UNINITIALIZED || k == attr::names::ALLOCKIND_ZEROED,
                    "{name}: unknown allockind spelling {k:?}"
                );
            }
        }
    }

    /// `nosync` is stamped on EXACTLY the helpers that touch no atomic /
    /// observable synchronised state: the two exception-state pollers, the
    /// pure `sdiv_magic` transform, and the host cache-size query.
    #[test]
    fn nosync_is_carried_by_exactly_the_pure_and_polling_helpers() {
        for (name, set) in CATALOG {
            let expected = *name == sym::HAS_EXCEPTION
                || *name == sym::CURRENT_EXCEPTION_CLASS_ID
                || *name == sym::SDIV_MAGIC
                || *name == host_sym::LLC_BYTES;
            assert_eq!(set.nosync, expected, "{name}: nosync");
        }
    }

    /// `speculatable` is stamped on EXACTLY the two total, `memory(none)`
    /// queries. The attribute says a call may be executed where the program
    /// would not have executed it — sound only for a helper that cannot fault,
    /// diverge or observe anything, so the set is closed on purpose.
    #[test]
    fn speculatable_is_carried_by_exactly_the_total_pure_queries() {
        for (name, set) in CATALOG {
            let expected = *name == sym::SDIV_MAGIC || *name == host_sym::LLC_BYTES;
            assert_eq!(set.speculatable, expected, "{name}: speculatable");
            if set.speculatable {
                assert_eq!(
                    set.memory,
                    MemoryEffect::None,
                    "{name}: a speculatable helper must also read and write nothing"
                );
                assert!(
                    set.willreturn && set.nounwind,
                    "{name}: a speculatable helper must be total"
                );
            }
        }
    }

    /// `noreturn` is stamped on EXACTLY the process-terminating helpers.
    /// `THROW` / `NATIVE_THROW` stash into the TLS slot and RETURN (the poll
    /// epilogue propagates), so they must NOT be `noreturn`.
    #[test]
    fn noreturn_is_carried_by_exactly_the_terminating_helpers() {
        let terminating = [
            sym::UNHANDLED_EXCEPTION,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
            sym::EXIT,
        ];
        for (name, _) in CATALOG {
            let expected = terminating.contains(name);
            assert_eq!(never_returns(name), expected, "{name}: noreturn");
        }
        assert!(
            !never_returns(sym::THROW),
            "throw returns to the poll epilogue"
        );
        assert!(!never_returns(sym::NATIVE_THROW), "native throw returns");
    }

    /// `cold` is stamped on EXACTLY the exception / panic paths, and on NO
    /// allocator (a cold allocator would be laid off the hot path it drives).
    #[test]
    fn cold_is_carried_by_exactly_the_exception_paths() {
        let cold_set = [
            sym::UNHANDLED_EXCEPTION,
            sym::THROW,
            sym::NATIVE_THROW,
            sym::EXCEPTION_FREE,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
        ];
        for (name, set) in CATALOG {
            assert_eq!(set.cold, cold_set.contains(name), "{name}: cold");
        }
        for s in ALLOCATOR_MODEL_SYMBOLS {
            assert!(!entry(s).cold, "{s}: an allocator is never cold");
        }
    }

    /// Every catalogued runtime helper is `nounwind` — under `panic = abort`
    /// no runtime call can unwind, and the whole optimisation story (folding
    /// the `axle_has_exception` poll across calls) rests on it.
    #[test]
    fn every_catalog_entry_is_nounwind() {
        for (name, set) in CATALOG {
            assert!(
                set.nounwind,
                "{name}: every runtime helper must be nounwind"
            );
        }
    }

    /// `returns_noalias` is carried by EXACTLY the pointer-returning producers
    /// (allocators + string producers). A void / integer-returning helper that
    /// grew a return-position `noalias` would be nonsense LLVM might act on.
    #[test]
    fn returns_noalias_is_carried_by_exactly_the_pointer_producers() {
        let producers = [
            sym::MALLOC,
            sym::CALLOC,
            sym::HUGE_ALLOC,
            sym::HUGE_CALLOC,
            sym::SHARED_ALLOC,
            sym::ARENA_ALLOC_SLOW,
            sym::SPAWN_ARGS_ALLOC,
            sym::STRING_CONCAT_N,
            sym::STRING_CLONE,
            stdlib_text::STRING_CONCAT_MANGLED,
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ];
        for (name, set) in CATALOG {
            assert_eq!(
                set.returns_noalias,
                producers.contains(name),
                "{name}: returns_noalias"
            );
        }
    }

    /// Every row states a `memory(…)` verdict, and every **refusal** to bound
    /// one is named here with its reason.
    ///
    /// The type already forces a verdict to be typed out — `memory` is not an
    /// `Option`. What the type cannot force is that the verdict was *thought
    /// about*: `MemoryEffect::Unknown` emits exactly what an unclassified row
    /// used to, so a row that keeps it out of inertia is indistinguishable
    /// from one that keeps it out of necessity. Thirty-eight of these rows
    /// were in the first state, and each one made LLVM treat the call as a
    /// read-write clobber of every location.
    ///
    /// So the refusals are enumerated. A row that wants `Unknown` joins this
    /// list and says why above its entry in the catalogue; a row that drops
    /// off the list has to bound itself. The direction is the reason the list
    /// is worth its maintenance: **an under-claim is a silent miscompile**
    /// (LLVM forwards a load across a call that wrote it), an over-claim only
    /// loses a fold.
    #[test]
    fn every_row_states_a_memory_verdict_and_every_refusal_is_named() {
        // Deliberately unbounded, grouped by the argument that makes it so.
        let unbounded = [
            // Synchronisation edges: bounding the locations would let a plain
            // store sink past a release the program relies on publishing.
            sym::REFCOUNT_INCREMENT,
            sym::REFCOUNT_DECREMENT,
            sym::MUTEX_LOCK,
            sym::MUTEX_UNLOCK,
            // Drives user code — a resumed coroutine, a joined thread, a
            // registered destructor — so it reaches whatever that code reaches.
            sym::CORO_AWAIT,
            sym::THREAD_AWAIT,
            sym::FUTURE_WAIT_FOR,
            sym::FUTURE_CANCEL,
            sym::JOIN_BEGIN,
            sym::JOIN_STEP,
            sym::JOIN_TAKE_RAW,
            sym::JOIN_FINISH,
            sym::ARENA_RUN_FINALIZERS_TO,
            // Cold: ends the program or leaves the frame, with no hot code
            // around it for a summary to buy anything.
            sym::THROW,
            sym::NATIVE_THROW,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
            sym::UNHANDLED_EXCEPTION,
            sym::EXIT,
        ];
        for (name, set) in CATALOG {
            if set.memory == MemoryEffect::Unknown {
                assert!(
                    unbounded.contains(name),
                    "{name} leaves its memory effect unbounded without saying why. Either bound it, or list it in `unbounded` above with the argument that makes the refusal necessary — an absent summary is a full read-write clobber of every location, which is a wrong claim rather than a missing one."
                );
            } else {
                assert!(
                    !unbounded.contains(name),
                    "{name} is listed as deliberately unbounded but now carries a summary; drop it from the list"
                );
            }
        }
    }

    /// The bounded half, spelled out: which rows claim what, and why that is
    /// the shape of each family.
    #[test]
    fn bounded_summaries_partition_exactly() {
        // Pure reads of memory the caller can name.
        let read_only = [
            sym::HAS_EXCEPTION,
            sym::CURRENT_EXCEPTION_CLASS_ID,
            sym::STRING_BYTE_LEN,
            sym::STRING_BYTE_AT,
            sym::STRING_CHAR_COUNT_PREFIX,
        ];
        // Takes no pointer, reports on allocator- or runtime-private state.
        let inaccessible_read = [
            sym::ARENA_MARK,
            sym::ARENA_FINALIZERS_LEN,
            sym::FUTURE_IS_DONE,
            sym::TASK_IS_ALIVE,
        ];
        // Hands out (or takes back) storage the caller could not name before
        // the call — LLVM's own summary for a malloc-shaped callee.
        let allocator = [
            sym::MALLOC,
            sym::CALLOC,
            sym::HUGE_ALLOC,
            sym::HUGE_CALLOC,
            sym::SHARED_ALLOC,
            sym::ARENA_ALLOCATE,
            sym::SPAWN_ARGS_ALLOC,
            sym::ARENA_PUSH_FINALIZER,
            sym::TAKE_EXCEPTION,
        ];
        // Same summary, different claim: runtime-private state read AND
        // written, with no storage handed out. The write is what stops two
        // reads of the monotonic clock folding into one.
        let inaccessible_readwrite = [sym::NOW];
        // Reaches its pointer arguments and private bookkeeping, and no
        // caller global: releases, the arena's out-parameter writers, the
        // registrar, and the string producers.
        let arg_and_private = [
            sym::FREE,
            sym::HUGE_FREE,
            sym::SPAWN_ARGS_FREE,
            sym::EXCEPTION_FREE,
            sym::ARENA_ALLOC_SLOW,
            sym::ARENA_RESET,
            sym::ARENA_RESET_TO_MARK,
            sym::CORO_CREATE,
            sym::STRING_CONCAT_N,
            sym::STRING_CLONE,
            stdlib_text::STRING_CONCAT_MANGLED,
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ];
        // Reads and writes nothing at all.
        let none = [sym::SDIV_MAGIC, host_sym::LLC_BYTES];

        for (name, set) in CATALOG {
            let expected = if read_only.contains(name) {
                MemoryEffect::ReadOnly
            } else if inaccessible_read.contains(name) {
                MemoryEffect::InaccessibleMemRead
            } else if allocator.contains(name) || inaccessible_readwrite.contains(name) {
                MemoryEffect::InaccessibleMem
            } else if arg_and_private.contains(name) {
                MemoryEffect::ArgAndInaccessibleMem
            } else if none.contains(name) {
                MemoryEffect::None
            } else {
                MemoryEffect::Unknown
            };
            assert_eq!(set.memory, expected, "{name}: memory summary");
        }
    }

    /// Cross-crate ABI lock: the offset-return allocator's LLVM symbol name is
    /// exactly the one the runtime exports, and the base allocators keep their
    /// libc / runtime spellings. A rename here without a matching runtime edit
    /// is a link-time break or a wrong-symbol link.
    #[test]
    fn catalog_symbol_names_match_the_abi_constants() {
        assert_eq!(sym::SHARED_ALLOC, "axle_shared_alloc");
        assert_eq!(sym::MALLOC, "malloc");
        assert_eq!(sym::CALLOC, "calloc");
        assert_eq!(sym::FREE, "free");
        assert_eq!(sym::HUGE_ALLOC, "__axle_runtime_huge_alloc");
        assert_eq!(sym::HUGE_CALLOC, "__axle_runtime_huge_calloc");
        assert_eq!(sym::ARENA_ALLOC_SLOW, "axle_arena_alloc_slow");
        assert_eq!(sym::SPAWN_ARGS_ALLOC, "axle_spawn_args_alloc");
        assert_eq!(sym::EXIT, "__axle_exit");
    }

    /// The catalogued allocators that ARE registered in `runtime_fn` agree on
    /// signature shape: `MALLOC` / `SHARED_ALLOC` are `(i64) -> ptr`, and every
    /// `allocsize` argument index the catalog stamps is a valid parameter
    /// slot for that signature (an out-of-range index is UB LLVM reads off a
    /// non-existent argument).
    #[test]
    fn catalogued_allocators_agree_with_runtime_fn_signatures() {
        use axle_common::abi::runtime_fn::{ReturnTy, RUNTIME_FUNCTIONS};
        let def = |symbol: &str| {
            RUNTIME_FUNCTIONS
                .iter()
                .find(|d| d.llvm_symbol == symbol)
                .unwrap_or_else(|| panic!("{symbol} missing from RUNTIME_FUNCTIONS"))
        };
        // Both catalogued allocators return a pointer from a single i64 size.
        for s in &[sym::MALLOC, sym::SHARED_ALLOC] {
            let d = def(s);
            assert_eq!(d.ret, ReturnTy::Ptr, "{s} returns a pointer");
            assert_eq!(d.params.len(), 1, "{s} takes one size argument");
        }
        // `SHARED_ALLOC` keeps its `(i64) -> ptr` runtime signature even though
        // it now carries no `allocsize` (the payload-offset return is why).
        assert!(
            entry(sym::SHARED_ALLOC).allocsize.is_none(),
            "shared alloc carries no allocsize despite its (i64)->ptr shape"
        );
        // Every catalogued `allocsize` index is a real parameter slot of the
        // signature the symbol is declared with. `apply_fn_plan` refuses an
        // out-of-range operand when the row is stamped, which is the guard
        // that holds in a build; this reads the same question off the two
        // tables, so a row and a signature that disagree fail here — naming
        // the row — rather than on whichever compilation first declares it.
        // Only the symbols `RUNTIME_FUNCTIONS` describes can be asked: the
        // libc bindings are declared from their own shapes.
        for (name, set) in CATALOG {
            let (Some(alloc), Some(d)) = (
                set.allocsize,
                RUNTIME_FUNCTIONS.iter().find(|d| d.llvm_symbol == *name),
            ) else {
                continue;
            };
            let arity = d.params.len() as u32;
            for slot in [Some(alloc.elt_size_arg), alloc.num_elts_arg]
                .into_iter()
                .flatten()
            {
                assert!(
                    slot < arity,
                    "{name}: allocsize names argument {slot} of a {arity}-parameter signature"
                );
            }
        }
    }

    // ─────────────────────── the row projected onto a plan ───────────────────────

    /// `malloc`'s row comes to exactly the attribute set LLVM reads off a
    /// libc allocator — asserted as an **equality of values**, with no LLVM
    /// context and no printed IR.
    ///
    /// This is what the projection buys. The previous shape stamped each
    /// column at the moment it read it, so the only way to ask what a row
    /// came to was to build a module, apply it, print the IR and search the
    /// text — a search that cannot tell `noalias` on the return from
    /// `noalias` on a parameter. A plan says which position each attribute
    /// lands on, and says it as data.
    #[test]
    fn malloc_row_projects_onto_the_libc_allocator_plan() {
        let set = entry(sym::MALLOC);
        assert_eq!(
            set.plan(sym::MALLOC),
            FnAttrPlan {
                // No `nosync`: libc's allocator takes a lock, so it
                // synchronises. That the row says so is checkable here and
                // was not before.
                fn_attrs: vec![AttrKind::Nounwind, AttrKind::Nofree, AttrKind::Willreturn],
                memory: attr::api::memory_effect_spec(MemoryEffect::InaccessibleMem),
                allocsize: Some(AllocSizePlan::bytes(0)),
                strings: vec![
                    (
                        attr::names::FN_ALLOCKIND.to_string(),
                        attr::names::ALLOCKIND_UNINITIALIZED.to_string()
                    ),
                    (
                        attr::names::FN_ALLOC_FAMILY.to_string(),
                        attr::names::ALLOC_FAMILY_MALLOC.to_string()
                    ),
                ],
                ret: ReturnAttrPlan {
                    attrs: vec![AttrKind::Noalias],
                    dereferenceable: None,
                },
                ..Default::default()
            }
        );
    }

    /// `noreturn` is the one attribute that is not a column: it comes from
    /// `abi::never_returns`, which sema reads too. The projection takes the
    /// symbol for exactly that, so the plan of a never-returning helper
    /// carries it and the plan of a row without one does not — and the pair
    /// is what would go silent if the projection stopped consulting the list.
    #[test]
    fn a_never_returning_symbol_earns_noreturn_from_the_shared_list() {
        assert!(
            never_returns(sym::EXIT),
            "the shared list names __axle_exit"
        );
        assert!(
            entry(sym::EXIT)
                .plan(sym::EXIT)
                .fn_attrs
                .contains(&AttrKind::Noreturn),
            "a never-returning helper's plan must carry noreturn"
        );
        assert!(
            !entry(sym::MALLOC)
                .plan(sym::MALLOC)
                .fn_attrs
                .contains(&AttrKind::Noreturn),
            "a returning allocator's plan must not"
        );
    }

    // ─────────────────── end-to-end round-trip through `apply` ───────────────────

    /// Stamping `SHARED_ALLOC` through the real `apply` path emits a
    /// return-position `noalias` and NONE of the allocator-model attributes in
    /// the printed IR. This is the standing proof at the IR level: even if a
    /// future edit reintroduced the columns to the row, this reads the actual
    /// LLVM output and fails.
    #[test]
    fn apply_shared_alloc_emits_noalias_but_no_allocator_model_in_ir() {
        let ctx = Context::create();
        let module = ctx.create_module("t");
        let ptr = ctx.ptr_type(inkwell::AddressSpace::default());
        let i64_ty = ctx.i64_type();
        let f = module.add_function(
            sym::SHARED_ALLOC,
            ptr.fn_type(&[i64_ty.into()], false),
            None,
        );
        apply(&ctx, sym::SHARED_ALLOC, f)
            .expect("the catalogued row must apply to the signature it is declared with");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("noalias"),
            "shared alloc keeps noalias; got:\n{ir}"
        );
        assert!(
            !ir.contains("allocsize"),
            "shared alloc must carry NO allocsize; got:\n{ir}"
        );
        assert!(
            !ir.contains("allockind"),
            "shared alloc must carry NO allockind; got:\n{ir}"
        );
        assert!(
            !ir.contains("alloc-family"),
            "shared alloc must carry NO alloc-family; got:\n{ir}"
        );
    }

    /// Stamping `MALLOC` through `apply` emits the full allocator model — the
    /// contrast that proves the `SHARED_ALLOC` absence above is a deliberate
    /// difference, not a broken stamping path.
    #[test]
    fn apply_malloc_emits_the_full_allocator_model_in_ir() {
        let ctx = Context::create();
        let module = ctx.create_module("t");
        let ptr = ctx.ptr_type(inkwell::AddressSpace::default());
        let i64_ty = ctx.i64_type();
        let f = module.add_function(sym::MALLOC, ptr.fn_type(&[i64_ty.into()], false), None);
        apply(&ctx, sym::MALLOC, f)
            .expect("the catalogued row must apply to the signature it is declared with");
        let ir = module.print_to_string().to_string();
        assert!(ir.contains("noalias"), "malloc is noalias; got:\n{ir}");
        assert!(ir.contains("allocsize(0)"), "malloc size arg 0; got:\n{ir}");
        assert!(
            ir.contains("\"allockind\"=\"alloc,uninitialized\""),
            "malloc allockind; got:\n{ir}"
        );
        assert!(
            ir.contains("\"alloc-family\"=\"malloc\""),
            "malloc family; got:\n{ir}"
        );
    }

    /// A symbol absent from `CATALOG` is a no-op for `apply` — no attribute is
    /// stamped, so an unrelated function keeps LLVM's pessimistic default.
    #[test]
    fn apply_unknown_symbol_stamps_nothing() {
        let ctx = Context::create();
        let module = ctx.create_module("t");
        let void = ctx.void_type();
        let f = module.add_function("not_a_runtime_symbol", void.fn_type(&[], false), None);
        apply(&ctx, "not_a_runtime_symbol", f)
            .expect("the catalogued row must apply to the signature it is declared with");
        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("nounwind") && !ir.contains("noalias"),
            "an uncatalogued symbol earns no attributes; got:\n{ir}"
        );
    }

    /// The native-producer gate stamps the producer columns on the two native
    /// string producers and is a no-op for a codegen-emitted producer
    /// (`__stringConcat`) and for a plain allocator (`malloc`).
    #[test]
    fn apply_if_native_producer_fires_only_for_native_rows() {
        use inkwell::values::AnyValue;
        let ctx = Context::create();
        let module = ctx.create_module("t");
        let ptr = ctx.ptr_type(inkwell::AddressSpace::default());
        // Native producer → columns stamped.
        let rep = module.add_function(
            stdlib_text::STRING_REPEAT_MANGLED,
            ptr.fn_type(&[ptr.into()], false),
            None,
        );
        apply_if_native_producer(&ctx, stdlib_text::STRING_REPEAT_MANGLED, rep)
            .expect("the catalogued row must apply to the signature it is declared with");
        assert!(
            rep.print_to_string().to_string().contains("noalias"),
            "native producer earns its noalias return"
        );
        // Codegen-emitted producer → gate is a no-op (applied via `apply`).
        let cat = module.add_function(
            stdlib_text::STRING_CONCAT_MANGLED,
            ptr.fn_type(&[ptr.into()], false),
            None,
        );
        apply_if_native_producer(&ctx, stdlib_text::STRING_CONCAT_MANGLED, cat)
            .expect("the catalogued row must apply to the signature it is declared with");
        assert!(
            !cat.print_to_string().to_string().contains("noalias"),
            "concat is codegen-emitted — the native gate must skip it"
        );
    }
}
