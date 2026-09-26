//! One row per runtime symbol: the attribute facts it carries.
//!
//! A flat keyed table and the column struct it is written in — nothing here
//! decides anything, and there is no seam inside it to split along. That is
//! why it is the one file under `hir_codegen/` the length gate exempts: a
//! table has no cohesion boundary, and cutting it at an arbitrary row would
//! make two files a reader has to search instead of one they can scan.
//!
//! The projection onto the kernel's `FnAttrPlan` and the three entry points
//! that apply it live in the sibling `plan` module, so the exemption covers
//! rows and not code.
//!
//! Adding an attribute is one line in [`RuntimeAttrSet`], one column in each
//! row that carries it, and one line in `plan`'s projection.
//!
//! # Every row is an unchecked claim about a body in another crate
//!
//! A row says what a Rust function in `axle_runtime` / `axle_stdlib` does. No
//! gate reads that function. `plan`'s suite is large, and every one of its
//! assertions is about **this table**: that the rows are unique, that the
//! families partition, that each symbol name matches its `axle_common::abi`
//! constant, that each allocator's shape agrees with the *declared* signature.
//! Those hold a row to the other rows and to the declaration; none of them
//! holds it to the implementation.
//!
//! So the failure this file cannot detect is a runtime function that grows a
//! side effect while its row stays put — a `ReadOnly` query that starts
//! caching into a static, a `nofree` helper that starts releasing. LLVM then
//! forwards a load across a call that wrote it, at `-O ≥ 1`, with no
//! diagnostic and no red test. That is why [`RuntimeAttrSet::memory`] demands a
//! written verdict per row and every comment names which way it runs: the
//! review of the pair is the only check there is, and it happens when the row
//! is written.
//!
//! A reviewer changing an `axle_runtime` body reaches this table through its
//! symbol, which is the one thread tying the two: a symbol here is spelled from
//! `axle_common::abi`, never inline (CONV-005).

use axle_common::abi::{host_symbol as host_sym, stdlib_text, symbol as sym};
use axle_hir::analysis::MemoryEffect;

use axle_codegen_kernel::annotate::AllocSizePlan;

use crate::hir_codegen::ctx::attr;

/// Bool-flagged attribute set for a single runtime symbol.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RuntimeAttrSet {
    /// Function never unwinds. Lets LLVM elide unwind-table entries
    /// and fold calls across throwing user-fn calls in the same BB.
    pub(super) nounwind: bool,
    /// Each call returns a pointer distinct from every other live
    /// pointer (libc allocator semantics). Stamped on the return
    /// position, not the function. Critical for vectorising
    /// `out[i] = a[i] * b[i]` style loops without TBAA.
    pub(super) returns_noalias: bool,
    /// Function does not free any memory the caller can observe.
    /// Lets LLVM hoist loads across the call.
    pub(super) nofree: bool,
    /// Function does not synchronise (no atomics on observable
    /// state). Permits cross-call CSE in multi-threaded code.
    pub(super) nosync: bool,
    /// Function is guaranteed to return (no infinite loops, no
    /// unbounded recursion). Pairs naturally with `nounwind`.
    pub(super) willreturn: bool,
    /// Function is on the cold path (throw / panic / abort).
    /// LLVM lays the body off the hot icache line and skips it for
    /// inlining unless explicitly forced. Independent of
    /// `noreturn` — a cold helper that returns (e.g. the polling
    /// `axle_native_throw`) still benefits.
    pub(super) cold: bool,
    /// `speculatable` — no side effects and safe to execute
    /// unconditionally. Lets LICM hoist a loop-invariant call out of a
    /// conditionally-executed loop block into the preheader (the whole win
    /// of `axle_sdiv_magic`: its magic prep is lifted above the loop even
    /// though the divisor-eligibility branch guards it). Stronger than
    /// `memory(none)` alone, which does not by itself license speculation
    /// past a guard.
    pub(super) speculatable: bool,
    /// `noinline` — the inliner must never fold this body into the caller.
    /// Load-bearing for `axle_sdiv_magic`: its body carries its own loop, so
    /// inlining it into a hot loop would sink that loop inside — unhoistable.
    /// Kept out-of-line, the whole call is a single LICM-hoistable unit.
    pub(super) noinline: bool,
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
    pub(super) allocsize: Option<AllocSizePlan>,
    /// `allockind` value (`"alloc,uninitialized"` for malloc /
    /// arena / shared / huge_alloc ; `"alloc,zeroed"` for calloc /
    /// huge_calloc). Tells LLVM the function is a fresh allocation
    /// returning either uninitialized or zero-initialised memory.
    /// Pairs with `alloc_family` to partition the allocator graph.
    pub(super) allockind: Option<&'static str>,
    /// `alloc-family` value (`"malloc"`, `"axle_shared"`,
    /// `"axle_huge"`). LLVM uses the family tag to know that two
    /// allocators from different families never share a free
    /// function — `axle_shared_alloc` returns can't be `free`d,
    /// `__axle_runtime_huge_alloc` returns can't be `axle_shared_free`d,
    /// etc.
    pub(super) alloc_family: Option<&'static str>,
    /// The typed `memory(...)` summary — **a required verdict**, not an
    /// option.
    ///
    /// It is required because the alternative is indistinguishable from a
    /// choice: an absent summary and a deliberate refusal to bound the
    /// callee emit the same IR, so a row nobody classified reads exactly
    /// like one somebody thought about.
    ///
    /// What an absent summary costs is not a missing hint but a wrong one.
    /// LLVM's default for a declaration is read-write on **every** location,
    /// so an un-summarised call kills every hoisted load, every load of a
    /// module global, and any vectorisation across it. For `malloc` /
    /// `calloc` / `free` `TargetLibraryInfo` supplies the summary at
    /// `-O ≥ 2`; for a name LLVM has never heard of — every `axle_*` symbol
    /// here — this table is the only description there is, and at `-O0` no
    /// inference pass runs for anyone.
    ///
    /// [`MemoryEffect::Unknown`] is therefore the *written* refusal: it
    /// emits nothing, as an absent summary would, but it has to be typed out and it
    /// has to be justified above the row. The direction each verdict runs is
    /// asymmetric and every comment must say which way: **an under-claim is
    /// a silent miscompile** (LLVM forwards a load across a call that did
    /// write it), **an over-claim is only a lost optimisation**.
    pub(super) memory: MemoryEffect,
    /// This row is a stdlib **native** (`@link(symbol = …)`) string producer —
    /// declared via the bodyless native path, not `declare_runtime`.
    /// Its purity is not analysed (no Axle body), so `plan::apply` never runs;
    /// `plan::apply_if_native_producer` is the gate that stamps its producer
    /// columns (`returns_noalias` / `nofree` / `willreturn`) on the native
    /// declaration, mirroring `plan::apply_if_readonly_query` for the pure-read
    /// rows. `nounwind` is already stamped upstream for every extern "C" fn.
    pub(super) native_producer: bool,
}

/// Per-symbol catalogue. Entries are matched by `==` against the
/// runtime symbol name passed to `plan::apply`. Symbols absent from the
/// catalogue keep the LLVM default (pessimistic).
///
/// # The `memory(...)` verdicts, stated once for the whole table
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
///    emitted inline as IR (`alloc/refcount/`), so the refusal costs the
///    cold fallback and nothing else.
/// 2. *Drives user code* (await, join, the finalizer drain). It reaches
///    whatever that code reaches; a summary would let LLVM forward a load
///    across a suspension — a miscompile, not a lost fold.
/// 3. *Cold* (throw, panic, exit). Ends the program or leaves the frame, with
///    no hot code around it for a summary to buy anything.
///
/// A row deviating from its family says so above itself; a row that follows it
/// says nothing, because saying it fifty times is how a table stops being read.
pub(super) const CATALOG: &[(&str, RuntimeAttrSet)] = &[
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
    // `axle_register_exception_class(name, id)` runs once per exception type in
    // `main`'s prologue: it reads the name through its argument and writes the
    // runtime's own registry, behind the runtime's own lock — no location a
    // caller can name, and no publication any user store relies on, so the
    // bounded summary stays true. It inserts into a growing table, so it may
    // free (`nofree` off) and it may block on the lock (`willreturn` off).
    // Once per process: `cold`.
    (
        sym::REGISTER_EXCEPTION_CLASS,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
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
            allocsize: Some(AllocSizePlan::elements(1, 0)),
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
            allocsize: Some(AllocSizePlan::elements(1, 0)),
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
    // The out-of-line arena bump allocator — the unwind / free / return
    // hints mirror `ARENA_ALLOC_SLOW`, while the allocsize / alloc-family /
    // noalias tags are left off: the inlined fast path is the malloc-like
    // one LLVM reasons about, and this entry stays conservative.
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
    // The three symbols the finalizing-object path uses. An absent row is not a
    // conservative one: it leaves a symbol without even `nounwind`, so every
    // registration in a loop reads as a call that may unwind and clobber
    // everything.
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
    // Declared through the codegen runtime path (`declare_runtime`), so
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
pub(super) const STUB: RuntimeAttrSet = RuntimeAttrSet {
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
