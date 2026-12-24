//! One row per runtime symbol: the attribute facts it carries.
//!
//! A flat keyed table and the column struct it is written in — nothing here
//! decides anything, and there is no seam inside it to split along. That is
//! why it is the one file of this crate the length gate exempts: a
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
//! # Every row is a claim about a body in another crate
//!
//! `plan`'s suite holds a row to the other rows and to the declared signature,
//! never to the implementation. Two shapes of that implementation are read by
//! `axle_internal_lint`'s `runtime-attr-claim` pass: a `memory(none)` row whose
//! function reaches a `static`, and a `willreturn` row whose function calls a
//! value it was handed.
//!
//! The rest no gate decides — a body that grows a side effect while its row
//! stays put, one that reaches user code through a `Drop` impl. LLVM then
//! forwards a load across a call that wrote it, at `-O ≥ 1`, with no
//! diagnostic and no red test. Hence [`RuntimeAttrSet::memory`]'s required
//! verdict and the "which way it runs" comment on every row: the review of the
//! pair covers what no pass reads.
//!
//! A reviewer changing an `axle_runtime` body reaches this table through its
//! symbol, which is the one thread tying the two: a symbol here is spelled from
//! `axle_common::abi`, never inline.

use axle_common::abi::{host_symbol as host_sym, stdlib_text, symbol as sym};
use axle_hir_core::verdict::MemoryEffect;

use axle_codegen_llvm_kernel::annotate::{AllocFnKind, AllocSizePlan};

use crate::optimization::attrs::names;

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
    /// `allocsize(elt_size_arg [, num_elts_arg])` — tells LLVM the allocation
    /// size at the call site is computed from the given argument indices.
    /// `num_elts_arg: None` is the `malloc`-shape (a single size argument);
    /// naming it is the `calloc`-shape (total = arg\[num_elts_arg\] *
    /// arg\[elt_size_arg\]). Critical for malloc-like CSE/DCE/hoist : LLVM can
    /// reason about the returned buffer's size without re-deriving it from the
    /// allocator's body.
    ///
    /// Named rather than a pair of positional `u32`s because the two
    /// indices are *swapped* between the two shapes — `malloc` sizes from
    /// argument 0, `calloc` from argument 1 — so a positional pair reads
    /// the same either way round.
    pub(super) allocsize: Option<AllocSizePlan>,
    /// The role flags LLVM reads as the integer attribute `allockind`:
    /// `FRESH_UNINITIALIZED` for malloc / arena / huge_alloc / frame,
    /// `FRESH_ZEROED` for calloc / huge_calloc. They let the optimiser
    /// delete a call whose block nothing reads, and treat the block as
    /// holding unspecified bytes until written. `alloc_family` partitions
    /// the allocator graph beside it.
    pub(super) allockind: Option<AllocFnKind>,
    /// `alloc-family` value — `"malloc"`, `"axle_huge"`, `"axle_arena"` or
    /// `"axle_frame"`. LLVM uses the family
    /// tag to know that two allocators from different families never share a
    /// free function, so a `__axle_runtime_huge_alloc` result is not `free`d
    /// and a frame block is not either.
    ///
    /// There is deliberately no `"axle_shared"` family: `axle_shared_alloc`
    /// returns a payload offset rather than the block base, so it carries no
    /// allocator model for the tag to describe.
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
/// allocator-private state that only this thread's own calls change — a read
/// summary tells LLVM a loop calling nothing that writes cannot change the
/// answer, so a value another thread moves never earns it. `InaccessibleMem`:
/// the malloc shape — the storage it hands out (or takes back into its own
/// pool) is memory no caller could name before the call, which is LLVM's own
/// summary for `malloc` — and, read as a claim about state, runtime-private
/// state written as well as read.
/// `ArgAndInaccessibleMem`: that, plus the pointer arguments a release or an
/// out-parameter writer touches — and still no caller global, so a load of one
/// stays live across the call.
///
/// **Unbounded — three arguments, and each row that claims one is listed in
/// `every_row_states_a_memory_verdict_and_every_refusal_is_named`.**
///
/// 1. *Synchronisation edges* (refcount, mutex, the task launch). Bounding the
///    locations would let LLVM sink a plain store to a global past a `Release`
///    the program relies on publishing; the acquiring thread would not see it,
///    and nothing on the failing path would name this table. The hot refcount
///    path is emitted inline as IR (`alloc/refcount/`), so the refusal costs
///    the cold fallback and nothing else.
/// 2. *Drives user code* (await, join, the finalizer drain). It reaches
///    whatever that code reaches; a summary would let LLVM forward a load
///    across a suspension — a miscompile, not a lost fold.
/// 3. *Cold* (throw, the timeout's raise, panic, exit). Ends the program or
///    leaves the frame, with no hot code around it for a summary to buy
///    anything.
///
/// A row deviating from its family says so above itself; a row that follows it
/// says nothing, because saying it fifty times is how a table stops being read.
pub(super) const CATALOG: &[(&str, RuntimeAttrSet)] = &[
    // Loop-invariant division magic prep: pure and total, so LLVM's LICM hoists
    // the call out of a loop with a loop-invariant divisor, leaving only the
    // cheap multiply in the body.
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
            noinline: true,
            memory: MemoryEffect::None,
            ..STUB
        },
    ),
    // Host last-level cache size: probed once and cached in a module-private
    // atomic, so from a caller's side the answer is a process-wide constant it
    // can neither name nor change.
    //
    // `memory(inaccessiblemem: rw)` and not `memory(none)`: the body reads that
    // atomic on every call and writes it on the first, so the call does touch
    // memory — what the location axis adds is that the memory is not the
    // caller's, which is what lets a caller's own loads stay live across it.
    // The declaration is the caller module's view, and the archive it names is
    // opaque there.
    //
    // The placement does not rest on this column: codegen emits the call in the
    // entry block, above every loop whose size test it feeds, and re-uses the
    // value from there (`mem/prefetch.rs`). `-O1` runs only the canonicalisation
    // pipeline, which has no LICM, so nothing was lifting it.
    //
    // Not `speculatable` either — the first call stores, and LLVM reads that
    // attribute as permission to run a call where the program would not have.
    (
        host_sym::LLC_BYTES,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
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
    // `axle_string_byte_len` reads a string's `i64` length header at `ptr - 8`
    // (null → 0). `readonly` lets LLVM CSE the header loads a `HashMap` `get`
    // repeats and hoist the loop-invariant one.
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
    // `axle_string_byte_at(ptr, i) -> i32` — bounds-checked read; an index past
    // the end yields -1 rather than throwing.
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
    // `axle_string_char_count_prefix(ptr, byte_end) -> i32` — the scan is bounded
    // by the string's own length, so the call always returns.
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
    // `axle_unhandled_exception` aborts the process: never returns, never
    // unwinds.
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
    // Runs once per exception type: reads the name arg, writes the runtime's
    // private registry behind its lock — no caller-nameable location. It grows
    // a table (`nofree` off) and may block on the lock (`willreturn` off).
    (
        sym::REGISTER_EXCEPTION_CLASS,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    (
        sym::REGISTER_EXCEPTION_CLASSES,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // `axle_exception_free(ptr)` frees a caught exception object on any catch
    // handler exit that abandons it — the normal-completion edge, each
    // `return` / `break` / `continue`, and a `throw` that leaves the body. It DOES free — `nofree` stays OFF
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
    (
        sym::MALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            // `malloc(size)` — single size argument at index 0.
            allocsize: Some(AllocSizePlan::bytes(0)),
            allockind: Some(AllocFnKind::FRESH_UNINITIALIZED),
            alloc_family: Some(names::ALLOC_FAMILY_MALLOC),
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
            allockind: Some(AllocFnKind::FRESH_ZEROED),
            alloc_family: Some(names::ALLOC_FAMILY_MALLOC),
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
    // The huge tier's release: a null check then `munmap` on the argument's own
    // mapping or `libc::free` on it (the pointer's alignment is the tier
    // discriminator), so it touches only the argument's allocation plus
    // allocator-private bookkeeping. `nofree` off — freeing is the point.
    (
        sym::HUGE_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // The `mmap` / `munmap` trim path inside the runtime never observes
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
            allockind: Some(AllocFnKind::FRESH_UNINITIALIZED),
            alloc_family: Some(names::ALLOC_FAMILY_AXLE_HUGE),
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
            allockind: Some(AllocFnKind::FRESH_ZEROED),
            alloc_family: Some(names::ALLOC_FAMILY_AXLE_HUGE),
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `axle_shared_alloc` — refcounted-heap allocator. A fresh, distinct user
    // pointer, so `returns_noalias` plus the purity hints are sound. It carries no
    // allocator-model columns on purpose: the runtime returns the **payload**, not
    // the base, so a modellable size would let LLVM elide a call whose value looks
    // unused, dropping the constructor's init store and reading uninitialised memory.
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
    // `axle_shared_cache_alloc(total)` — a recycled or fresh block nobody else
    // holds. The fold leaves this call behind the inlined `axle_shared_alloc`
    // declared with rustc's attributes only. State is the free list
    // (`inaccessiblemem`); it never releases a block. No allocator model: the
    // pair is the cache's own free, not libc's.
    (
        sym::SHARED_CACHE_ALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `axle_shared_cache_free(base, total)` — writes the block's first word
    // (`argmem`) or gives a full class back to the allocator, so not `nofree`.
    (
        sym::SHARED_CACHE_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // `axle_arena_alloc_slow(size, cursor, base, end)` — slow path
    // for the inlined arena bump pointer.
    (
        sym::ARENA_ALLOC_SLOW,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            allocsize: Some(AllocSizePlan::bytes(0)),
            allockind: Some(AllocFnKind::FRESH_UNINITIALIZED),
            alloc_family: Some(names::ALLOC_FAMILY_AXLE_ARENA),
            // `argmem` because the out-parameters are real: the signature writes the
            // cursor / base / end / counts back through pointers the caller owns. A
            // summary of `inaccessiblemem` alone would be an under-claim, and an
            // under-claim is the direction that miscompiles.
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Refcount increment — NOT `nosync` (it is an atomic op), and no
    // return-position `noalias` (it returns no pointer).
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
    // Refcount decrement — `nofree` is intentionally OFF: the last-strong-drop
    // path is the one the caller then pairs with the destructor +
    // `axle_shared_free`, so the decrement sits on the free chain.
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
    // `inaccessiblemem: read` is exact: `axle_arena_mark(cursor: i64) -> u64`
    // receives no pointer and reads only allocator-private thread-locals. It
    // cannot touch `@axle_arena_cursor`, which the inline fast path names — so
    // without the summary LLVM reloads that cursor after every mark.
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
    // scope's mark: the same shape as `ARENA_MARK`, so the mark's other loads
    // survive it.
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
    // `axle_arena_run_finalizers_to` is **deliberately unbounded**: it runs
    // user destructors, which reach whatever they reach. The reclaim that
    // follows it is a separate symbol precisely so it can state a bound.
    //
    // `willreturn` is off for that same reason — a destructor that loops is a
    // path on which the call does not come back, and the attribute is exactly
    // the promise that none exists. The rows that drive user code for the same
    // reason (`AWAIT`, `CORO_AWAIT`, `JOIN_STEP`) withhold it too.
    (
        sym::ARENA_RUN_FINALIZERS_TO,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Releases every chunk and big allocation taken since the mark — it DOES
    // free, so `nofree` stays off, as for `ARENA_RESET`.
    (
        sym::ARENA_RESET_TO_MARK,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // May block indefinitely under contention (NOT `willreturn`) and
    // synchronises (NOT `nosync`); it never unwinds across the FFI boundary.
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
    (
        sym::NOW,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            // Reads the monotonic clock: no pointer in, no caller-nameable
            // memory touched, so a load of a module global survives the call.
            // Read-WRITE deliberately: a `read`-only summary invites folding
            // two clock reads into one, zeroing every measured duration. The
            // over-claim costs a fold; the other direction costs the measurement.
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // `__axle_exit` terminates the process: never returns, never unwinds.
    (
        sym::EXIT,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // ── Coroutine runtime family ──────────────────────────────
    // Under `panic = "abort"` no runtime helper can unwind, so the family is
    // `nounwind` — without it every `axle_coro_*` call is an unwind barrier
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
            allockind: Some(AllocFnKind::FRESH_UNINITIALIZED),
            alloc_family: Some(names::ALLOC_FAMILY_AXLE_FRAME),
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
    // Registers a frame and returns a handle: reads the frame arg, writes
    // allocator-private table state, runs no user code. The summary reaches no
    // `other` memory, so a caller global load stays live across the create —
    // unlike `axle_coro_start` and `axle_coro_await`, which run coroutine
    // bodies.
    (
        sym::CORO_CREATE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // Non-driving readiness peeks — bounded to `inaccessiblemem`, so the resume
    // fn's frame-field loads stay live across every re-entry guard.
    //
    // Read-WRITE deliberately, like `__axle_now`: the answer is runtime state
    // another thread writes (a peer carrier settling the task). A `read`
    // summary lets LICM lift the call out of a `while (t.isAlive())` loop that
    // writes nothing, and the loop spins forever on its first answer. The
    // over-claim costs a fold; the under-claim is a hang.
    //
    // The two guards claim neither `willreturn` nor `nofree`: on a wait for a
    // primitive they take its lock, and may drop the last share of it.
    (
        sym::CORO_IS_DONE,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    (
        sym::CORO_IS_DONE_BY,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    (
        sym::TASK_IS_ALIVE,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: MemoryEffect::InaccessibleMem,
            ..STUB
        },
    ),
    // The stackful launch: mints a handle and files the task block here or
    // lends it to a peer carrier, which may start running the body before the
    // call returns. A synchronisation edge, so unbounded — a summary would let
    // a plain store the task reads sink past the hand-off. Its refusals raise
    // through the exception slot and return 0; nothing unwinds.
    (
        sym::TASK_SPAWN,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::TASK_SPAWN_RELEASING,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // The launch of a machine with no stack: the task door's edge, crossed by a
    // frame instead of a block.
    (
        sym::CORO_LAUNCH,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // The expiry edge of `t.timeout(ms)`: stashes a `TimeoutException` in the
    // thread's slot and returns to the poll that follows, like
    // `axle_native_throw` — cold, never unwinding, never `noreturn`.
    (
        sym::RAISE_TIMEOUT,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Runs the first segment of a coroutine body on the caller's stack: user
    // code that writes any memory and frees, and may loop. The body's
    // exception is captured into the handle, so nothing unwinds out of it.
    (
        sym::CORO_START,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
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
        sym::AWAIT,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::CORO_WAIT_UNTIL,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Drops an unfinished task (frees the frame → `nofree` OFF); returns.
    (
        sym::CORO_CANCEL,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // `Future::all` join family — driving/allocating helpers that never unwind.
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
        sym::JOIN_COUNT,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    (
        sym::JOIN_RESULTS,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // Reclaims the join collector, which on the threw path still owns the
    // values it collected and releases them through their element destructor —
    // user code, so no `willreturn`, for the reason the arena's finalizer
    // runner gives.
    (
        sym::JOIN_FINISH,
        RuntimeAttrSet {
            nounwind: true,
            memory: MemoryEffect::Unknown,
            ..STUB
        },
    ),
    // `a + b` → `__stringConcat` allocates a fresh `AxleString` from two
    // read-only inputs. Declared under its mangled name, so it must be enrolled
    // here to earn what its `repeat` / `txtFormatDecimal` neighbours carry.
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
    // A wide interpolation (a flat `StringConcat` of at least
    // `limits::STRING_CONCAT_VARIADIC_MIN_PARTS` parts) lowers to one
    // `axle_string_concat_n` producing a fresh `AxleString` — the shape of
    // `__stringConcat` above. Without the row the *more expensive* variadic path
    // would carry not even `nounwind`; no `allocsize`, the size is a sum of lengths.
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
    // `axle_string_clone` — the cold fallback of the inlined element
    // acquisition: a fresh `AxleString` from a borrowed source. Load-bearing
    // there because the fast `malloc` arm is `noalias`; an unattributed shim
    // would make the pointer merged in the φ aliasing-opaque, defeating the
    // inlining. No `allocsize`: the size is the source's length.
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
    // `axle_string_pool_free(base, total)` — the release behind every owned-string
    // drop, reached through the folded `axle_string_free` leaf. It pushes the
    // block onto the thread's free list (a write to the block's first word, so
    // `argmem`, plus the list itself, runtime-private) or hands it back to the
    // allocator, hence not `nofree`. It reaches no caller global: the process-wide
    // hash key and every module global stay live across it, which is the point of
    // the row — an unsummarised release is a clobber of all of them. Straight-line
    // and non-blocking, so `willreturn`.
    //
    // The matching allocation, `axle_string_pool_alloc`, has no row: its call site
    // stamps the allocator attributes itself, and a row would have to repeat the
    // allocator model that site already owns.
    (
        sym::STRING_POOL_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            memory: MemoryEffect::ArgAndInaccessibleMem,
            ..STUB
        },
    ),
    // `s.repeat(n)` and `i64ToString`'s decimal formatter: fresh `AxleString`
    // producers like `__stringConcat`, but declared via the bodyless *native*
    // path, so `native_producer` earns them the rest through
    // `apply_if_native_producer`. Without it a dead `.repeat` temp survives DSE.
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

/// Identity row. Partial table entries spell `..STUB` rather than
/// the `RuntimeAttrSet { ..Default::default() }`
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// The row catalogued under `symbol`. A missing row fails the test, because
    /// the identity row is the conservative default and reading it as a claim
    /// would hide the omission.
    fn row_of(symbol: &str) -> RuntimeAttrSet {
        CATALOG
            .iter()
            .find(|(name, _)| *name == symbol)
            .map(|(_, row)| *row)
            .expect("the symbol has a catalogued row")
    }

    /// The symbols whose row satisfies `holds`, in table order.
    fn symbols_where(holds: impl Fn(&RuntimeAttrSet) -> bool) -> Vec<&'static str> {
        CATALOG
            .iter()
            .filter(|(_, row)| holds(row))
            .map(|(name, _)| *name)
            .collect()
    }

    /// The identity row claims nothing and states the conservative memory verdict,
    /// so a row that names only what it means inherits exactly that.
    #[test]
    fn test_stub_row_claims_nothing_and_states_unknown_memory() {
        let stub = STUB;
        assert!(
            !stub.nounwind
                && !stub.returns_noalias
                && !stub.nofree
                && !stub.nosync
                && !stub.willreturn
                && !stub.cold
                && !stub.speculatable
                && !stub.noinline
                && !stub.native_producer,
            "the identity row sets no flag"
        );
        assert!(
            stub.allocsize.is_none() && stub.allockind.is_none() && stub.alloc_family.is_none(),
            "the identity row carries no allocator model"
        );
        assert!(
            matches!(stub.memory, MemoryEffect::Unknown),
            "an unstated row must inherit the conservative verdict"
        );
    }

    /// `row_of` returns the first match, so a second row under one name would be
    /// dead text that a reader cannot tell from the live one.
    #[test]
    fn test_catalogue_names_each_symbol_in_one_row() {
        let mut seen: HashSet<&str> = HashSet::new();
        for (symbol, _) in CATALOG {
            assert!(
                seen.insert(*symbol),
                "{symbol} has two rows; the first would shadow the second"
            );
        }
    }

    /// Under `panic = "abort"` no runtime helper unwinds, and an absent flag would
    /// make every call to it an unwind barrier that blocks folding across it.
    #[test]
    fn test_every_row_is_nounwind_under_abort_panics() {
        let unwinding = symbols_where(|row| !row.nounwind);
        assert!(unwinding.is_empty(), "rows without nounwind: {unwinding:?}");
    }

    /// `memory(none)` lets LLVM move a call past every store, so only the pure
    /// magic prep, whose body reads and writes nothing, may claim it.
    #[test]
    fn test_only_the_magic_prep_claims_memory_none() {
        let pure = symbols_where(|row| matches!(row.memory, MemoryEffect::None));
        assert_eq!(pure, vec![sym::SDIV_MAGIC]);
    }

    /// `speculatable` licenses running a call the program might not reach. Only the
    /// magic prep's body is total enough for that, and its divisor guard is the
    /// reason it is also kept out of line.
    #[test]
    fn test_only_the_magic_prep_is_speculatable_and_stays_out_of_line() {
        let speculatable = symbols_where(|row| row.speculatable);
        assert_eq!(speculatable, vec![sym::SDIV_MAGIC]);
        assert!(
            row_of(sym::SDIV_MAGIC).noinline,
            "a speculated call kept inlinable would sink its own loop into the hot one"
        );
    }

    /// A pure reader neither frees what the caller holds nor may diverge, and LLVM
    /// relies on both to CSE and hoist the read.
    #[test]
    fn test_read_only_rows_neither_free_nor_may_diverge() {
        let readers = symbols_where(|row| matches!(row.memory, MemoryEffect::ReadOnly));
        assert!(!readers.is_empty(), "the reader rows exist");
        for symbol in readers {
            let row = row_of(symbol);
            assert!(
                row.nofree && row.willreturn,
                "{symbol} is a reader and must state nofree and willreturn"
            );
        }
    }

    /// The rows that drive user code take the unbounded verdict and withhold
    /// `willreturn`: a destructor or a coroutine body can loop, and the attribute
    /// promises that none does.
    #[test]
    fn test_drive_user_code_rows_take_the_unbounded_verdict_without_willreturn() {
        for symbol in [
            sym::AWAIT,
            sym::CORO_START,
            sym::CORO_AWAIT,
            sym::CORO_WAIT_UNTIL,
            sym::JOIN_STEP,
            sym::ARENA_RUN_FINALIZERS_TO,
        ] {
            let row = row_of(symbol);
            assert!(
                matches!(row.memory, MemoryEffect::Unknown),
                "{symbol} drives user code, which reaches whatever it reaches"
            );
            assert!(
                !row.willreturn,
                "{symbol} may loop in user code, so willreturn is withheld"
            );
        }
    }

    /// A synchronisation edge takes the unbounded verdict: a summary would let LLVM
    /// sink a store that another thread must see past the release or the launch.
    #[test]
    fn test_synchronisation_edges_take_the_unbounded_verdict() {
        for symbol in [
            sym::REFCOUNT_INCREMENT,
            sym::REFCOUNT_DECREMENT,
            sym::MUTEX_LOCK,
            sym::TASK_SPAWN,
            sym::TASK_SPAWN_RELEASING,
            sym::CORO_LAUNCH,
        ] {
            assert!(
                matches!(row_of(symbol).memory, MemoryEffect::Unknown),
                "{symbol} publishes state to another thread"
            );
        }
    }

    /// Synchronising rows never claim `nosync`, which would let LLVM CSE a call
    /// across another thread's publication.
    #[test]
    fn test_synchronising_rows_never_claim_nosync() {
        for symbol in [
            sym::MUTEX_LOCK,
            sym::MUTEX_UNLOCK,
            sym::REFCOUNT_INCREMENT,
            sym::REFCOUNT_DECREMENT,
            sym::TASK_SPAWN,
            sym::TASK_SPAWN_RELEASING,
            sym::CORO_LAUNCH,
            sym::AWAIT,
        ] {
            assert!(!row_of(symbol).nosync, "{symbol} synchronises");
        }
    }

    /// A cold refusal ends the program or leaves the frame, so it takes the unbounded
    /// verdict and the cold attribute that keeps its body off the hot path.
    #[test]
    fn test_cold_refusals_are_cold_and_unbounded() {
        for symbol in [
            sym::THROW,
            sym::NATIVE_THROW,
            sym::UNHANDLED_EXCEPTION,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
            sym::RAISE_TIMEOUT,
        ] {
            let row = row_of(symbol);
            assert!(
                row.cold && matches!(row.memory, MemoryEffect::Unknown),
                "{symbol} must be cold and unbounded"
            );
        }
    }

    /// A row that releases memory leaves `nofree` off, so LLVM keeps the call on the
    /// free graph and never assumes the released block stays live.
    #[test]
    fn test_releasing_rows_never_claim_nofree() {
        for symbol in [
            sym::FREE,
            sym::HUGE_FREE,
            sym::SHARED_CACHE_FREE,
            sym::SPAWN_ARGS_FREE,
            sym::ARENA_RESET,
            sym::ARENA_RESET_TO_MARK,
            sym::STRING_POOL_FREE,
            sym::EXCEPTION_FREE,
            sym::REFCOUNT_DECREMENT,
        ] {
            assert!(!row_of(symbol).nofree, "{symbol} releases memory");
        }
    }

    /// Read-write on purpose: a `read` summary would let LLVM fold two clock reads
    /// into one, or lift a readiness poll out of a spin loop that waits on another
    /// thread's write.
    #[test]
    fn test_clock_and_readiness_peeks_stay_read_write() {
        for symbol in [
            sym::NOW,
            sym::CORO_IS_DONE,
            sym::CORO_IS_DONE_BY,
            sym::TASK_IS_ALIVE,
        ] {
            assert!(
                matches!(row_of(symbol).memory, MemoryEffect::InaccessibleMem),
                "{symbol} must not be summarised as read-only"
            );
        }
    }

    /// The arena cursor readers take no pointer and read only allocator-private
    /// state, so the read summary is exact. Anything weaker reloads the cursor after
    /// every mark; anything stronger would claim writes that never happen.
    #[test]
    fn test_arena_cursor_readers_take_the_read_only_half_of_allocator_state() {
        for symbol in [sym::ARENA_MARK, sym::ARENA_FINALIZERS_LEN] {
            assert!(
                matches!(row_of(symbol).memory, MemoryEffect::InaccessibleMemRead),
                "{symbol} reads allocator state and writes none"
            );
        }
    }

    /// The malloc shape: a fresh pointer no caller can alias, a size the optimiser
    /// may reason from, and the allocator model that describes both.
    #[test]
    fn test_allocator_rows_carry_the_full_malloc_shape() {
        for symbol in [
            sym::MALLOC,
            sym::CALLOC,
            sym::HUGE_ALLOC,
            sym::HUGE_CALLOC,
            sym::ARENA_ALLOC_SLOW,
            sym::SPAWN_ARGS_ALLOC,
        ] {
            let row = row_of(symbol);
            assert!(
                row.returns_noalias && row.nofree,
                "{symbol} returns a fresh block"
            );
            assert!(
                row.allocsize.is_some() && row.allockind.is_some() && row.alloc_family.is_some(),
                "{symbol} carries the malloc shape"
            );
        }
    }

    /// These allocators return something other than the libc pair's block: a payload
    /// past a header, a cache's own free, or the conservative arena bump. An
    /// allocator model would claim a size and a family that are false for them.
    #[test]
    fn test_non_libc_allocators_carry_no_allocator_model() {
        for symbol in [
            sym::SHARED_ALLOC,
            sym::SHARED_CACHE_ALLOC,
            sym::ARENA_ALLOCATE,
        ] {
            let row = row_of(symbol);
            assert!(
                row.allocsize.is_none() && row.allockind.is_none() && row.alloc_family.is_none(),
                "{symbol} must not describe a size or a family"
            );
        }
    }

    /// Two allocators share a family only when one frees what the other hands out:
    /// the huge tier and the arena each keep their own family, apart from libc's.
    #[test]
    fn test_allocator_families_name_the_tier_that_owns_the_block() {
        assert_eq!(
            row_of(sym::MALLOC).alloc_family,
            Some(names::ALLOC_FAMILY_MALLOC)
        );
        assert_eq!(
            row_of(sym::CALLOC).alloc_family,
            Some(names::ALLOC_FAMILY_MALLOC)
        );
        assert_eq!(
            row_of(sym::HUGE_ALLOC).alloc_family,
            Some(names::ALLOC_FAMILY_AXLE_HUGE)
        );
        assert_eq!(
            row_of(sym::HUGE_CALLOC).alloc_family,
            Some(names::ALLOC_FAMILY_AXLE_HUGE)
        );
        assert_eq!(
            row_of(sym::ARENA_ALLOC_SLOW).alloc_family,
            Some(names::ALLOC_FAMILY_AXLE_ARENA)
        );
        assert_eq!(
            row_of(sym::SPAWN_ARGS_ALLOC).alloc_family,
            Some(names::ALLOC_FAMILY_AXLE_FRAME)
        );
    }

    /// LLVM reads the kind and the family as one allocator description, and a size
    /// is only meaningful with a kind to attach it to.
    #[test]
    fn test_every_row_states_its_allocator_model_as_a_whole() {
        for (symbol, row) in CATALOG {
            assert_eq!(
                row.allockind.is_some(),
                row.alloc_family.is_some(),
                "{symbol}: kind and family go together"
            );
            assert!(
                row.allocsize.is_none() || row.allockind.is_some(),
                "{symbol}: a size needs an allocation kind"
            );
        }
    }

    /// The string producers return a fresh block whose size is a sum of lengths the
    /// table cannot state, so they carry the fresh-pointer shape and no size.
    #[test]
    fn test_string_producers_return_fresh_blocks_without_a_size_model() {
        for symbol in [
            stdlib_text::STRING_CONCAT_MANGLED,
            sym::STRING_CONCAT_N,
            sym::STRING_CLONE,
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ] {
            let row = row_of(symbol);
            assert!(
                row.returns_noalias && row.nofree,
                "{symbol} returns a fresh block"
            );
            assert!(
                row.allocsize.is_none(),
                "{symbol} sizes its block from lengths, not from an argument"
            );
        }
    }

    /// Native producers take their producer columns from the bodyless path, which
    /// reads this flag, so exactly the two bodyless fresh-string natives set it.
    #[test]
    fn test_native_producer_flag_marks_exactly_the_bodyless_string_natives() {
        let mut natives = symbols_where(|row| row.native_producer);
        natives.sort_unstable();
        let mut expected = vec![
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ];
        expected.sort_unstable();
        assert_eq!(natives, expected);
    }
}
