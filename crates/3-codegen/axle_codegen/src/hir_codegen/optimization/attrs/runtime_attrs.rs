//! Catalogue of LLVM function attributes for the runtime helpers
//! Axle's codegen emits (`axle_*`, `malloc` / `calloc` / `free`).
//!
//! Centralises every per-symbol attribute decision into a single
//! keyed table — new attributes land by adding a column to
//! [`RuntimeAttrSet`] + a row to [`CATALOG`]. The catalog covers
//! `nounwind`, `noreturn`, return-position `noalias`, `nofree`,
//! `nosync`, `willreturn`, `cold`, `allocsize`, `allockind`,
//! `alloc_family`, and the typed `memory(...)` summary (the `memory`
//! column, mapped onto the kernel spec by `attr::api::memory_effect_spec`
//! and stamped via the kernel `apply_fn_memory_effect`).

use crate::hir_codegen::ctx::attr;
use axle_codegen_kernel::{
    apply_fn_allocsize, apply_fn_attr, apply_fn_memory_effect, apply_fn_string, apply_return_attr,
    AttrKind,
};
use axle_common::abi::stdlib_text;
use axle_common::abi::symbol as sym;
use axle_hir::analysis::MemoryEffect;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Bool-flagged attribute set for a single runtime symbol. Adding
/// a new attribute is one line in this struct + one column in
/// [`CATALOG`] + one stamp in [`apply_set`].
#[derive(Debug, Clone, Copy, Default)]
struct RuntimeAttrSet {
    /// Function never unwinds. Lets LLVM elide unwind-table entries
    /// and fold calls across throwing user-fn calls in the same BB.
    nounwind: bool,
    /// Function never returns to the caller. Anything dominated by
    /// the call is dead.
    noreturn: bool,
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
    /// `allocsize(elt_size_arg [, num_elts_arg])` — tells LLVM the
    /// allocation size at the call site is computed from the given
    /// argument indices. `Some((i, None))` is the `malloc`-shape
    /// (single size arg) ; `Some((i, Some(j)))` is the `calloc`-shape
    /// (total = arg[j] * arg[i]). Critical for malloc-like CSE/DCE/
    /// hoist : LLVM can reason about the returned buffer's size
    /// without re-deriving it from the allocator's body.
    allocsize_args: Option<(u32, Option<u32>)>,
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
    /// Typed `memory(...)` summary stamped via the kernel
    /// `apply_fn_memory_effect` (mapped from this Axle `MemoryEffect` by
    /// `attr::api::memory_effect_spec`) —
    /// LLVM's structured replacement for the `readonly` / `argmemonly`
    /// / `inaccessiblememonly` enums removed in LLVM 16. `None` leaves
    /// LLVM's conservative default (full r/w everywhere).
    ///
    /// The location axis is load-bearing, not decoration:
    /// `MemoryEffect::ReadOnly` still lets a call clobber nothing but
    /// still *read* caller-visible memory, whereas
    /// `MemoryEffect::InaccessibleMemRead` states the call touches no
    /// caller-nameable memory at all — which is what keeps a load of a
    /// module global live across it.
    memory: Option<MemoryEffect>,
    /// This row is a stdlib **native** (`@link_name`) string producer —
    /// declared via the bodyless native path, not `declare_runtime_fn`.
    /// Its purity is not analysed (no Axle body), so [`apply`] never runs;
    /// [`apply_if_native_producer`] is the gate that stamps its producer
    /// columns (`returns_noalias` / `nofree` / `willreturn`) on the native
    /// declaration, mirroring [`apply_if_readonly_query`] for the pure-read
    /// rows. `nounwind` is already stamped upstream for every native fn.
    native_producer: bool,
}

/// Per-symbol catalogue. Entries are matched by `==` against the
/// runtime symbol name passed to [`apply`]. Symbols absent from the
/// catalogue keep the LLVM default (pessimistic).
const CATALOG: &[(&str, RuntimeAttrSet)] = &[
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
            memory: Some(MemoryEffect::ReadOnly),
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
            memory: Some(MemoryEffect::ReadOnly),
            ..STUB
        },
    ),
    (
        sym::TAKE_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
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
            memory: Some(MemoryEffect::ReadOnly),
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
            memory: Some(MemoryEffect::ReadOnly),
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
            memory: Some(MemoryEffect::ReadOnly),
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
            noreturn: true,
            cold: true,
            ..STUB
        },
    ),
    (
        sym::THROW,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
            ..STUB
        },
    ),
    (
        sym::NATIVE_THROW,
        RuntimeAttrSet {
            nounwind: true,
            cold: true,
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
            ..STUB
        },
    ),
    (
        sym::PANIC_MSG,
        RuntimeAttrSet {
            nounwind: true,
            noreturn: true,
            cold: true,
            ..STUB
        },
    ),
    (
        sym::PANIC_OOB,
        RuntimeAttrSet {
            nounwind: true,
            noreturn: true,
            cold: true,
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
            allocsize_args: Some((0, None)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_MALLOC),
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
            allocsize_args: Some((1, Some(0))),
            allockind: Some(attr::names::ALLOCKIND_ZEROED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_MALLOC),
            ..STUB
        },
    ),
    // `free` clearly DOES free memory — `nofree` stays off.
    (
        sym::FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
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
            allocsize_args: Some((0, None)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_HUGE),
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
            allocsize_args: Some((1, Some(0))),
            allockind: Some(attr::names::ALLOCKIND_ZEROED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_HUGE),
            ..STUB
        },
    ),
    // `axle_shared_alloc` — refcounted-heap allocator. `returns_noalias`
    // only: it hands back the **payload** (16 bytes into the real block, the
    // refcount header at `user_ptr - 16`), so the allocator-model attributes
    // (`allocsize`/`allockind`/`alloc_family` — all assuming the return IS the
    // allocation base) are a lie. With them, LLVM's O2 allocator passes elide
    // the "dead" allocation and drop the ctor's init store → uninitialised
    // read, a miscompile of every refcounted program at `-O ≥ 2`. (`malloc` /
    // `huge_alloc` keep the full set — they return the block base.)
    (
        sym::SHARED_ALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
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
            allocsize_args: Some((0, None)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_ARENA),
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
            ..STUB
        },
    ),
    // Arena reset recycles the chunk freelist — it DOES free, so
    // `nofree` stays off; it never unwinds and always returns.
    (
        sym::ARENA_RESET,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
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
            memory: Some(MemoryEffect::InaccessibleMemRead),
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
            ..STUB
        },
    ),
    // `__axle_exit` terminates the process — never returns, never
    // unwinds. Anything dominated by the call is dead.
    (
        sym::EXIT,
        RuntimeAttrSet {
            nounwind: true,
            noreturn: true,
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
            allocsize_args: Some((0, None)),
            allockind: Some(attr::names::ALLOCKIND_UNINITIALIZED),
            alloc_family: Some(attr::names::ALLOC_FAMILY_AXLE_FRAME),
            ..STUB
        },
    ),
    // Frees a coroutine frame — `nofree` OFF; returns promptly.
    (
        sym::SPAWN_ARGS_FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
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
            memory: Some(MemoryEffect::ArgAndInaccessibleMem),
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
            memory: Some(MemoryEffect::InaccessibleMemRead),
            ..STUB
        },
    ),
    (
        sym::TASK_IS_ALIVE,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            memory: Some(MemoryEffect::InaccessibleMemRead),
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
            ..STUB
        },
    ),
    (
        sym::THREAD_AWAIT,
        RuntimeAttrSet {
            nounwind: true,
            ..STUB
        },
    ),
    (
        sym::FUTURE_WAIT_FOR,
        RuntimeAttrSet {
            nounwind: true,
            ..STUB
        },
    ),
    // Drops an unfinished future (frees the frame → `nofree` OFF); returns.
    (
        sym::FUTURE_CANCEL,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            ..STUB
        },
    ),
    // `await all` join family — driving/allocating helpers that never unwind.
    (
        sym::JOIN_BEGIN,
        RuntimeAttrSet {
            nounwind: true,
            ..STUB
        },
    ),
    (
        sym::JOIN_STEP,
        RuntimeAttrSet {
            nounwind: true,
            ..STUB
        },
    ),
    (
        sym::JOIN_TAKE_RAW,
        RuntimeAttrSet {
            nounwind: true,
            ..STUB
        },
    ),
    (
        sym::JOIN_FINISH,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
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
            ..STUB
        },
    ),
];

/// Identity row used to spell out partial table entries via
/// `..STUB`. Avoids the `RuntimeAttrSet { ..Default::default() }`
/// dance which `const` doesn't accept (Default isn't const-stable).
const STUB: RuntimeAttrSet = RuntimeAttrSet {
    nounwind: false,
    noreturn: false,
    returns_noalias: false,
    nofree: false,
    nosync: false,
    willreturn: false,
    cold: false,
    allocsize_args: None,
    allockind: None,
    alloc_family: None,
    memory: None,
    native_producer: false,
};

/// Apply the catalogued attribute set for `symbol`. No-op when the
/// symbol is absent from [`CATALOG`].
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
) {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return;
    };
    apply_set(context, fn_val, set);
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
) {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return;
    };
    if set.memory != Some(MemoryEffect::ReadOnly) {
        return;
    }
    apply_set(context, fn_val, set);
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
) {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return;
    };
    if !set.native_producer {
        return;
    }
    apply_set(context, fn_val, set);
}

fn apply_set<'ctx>(context: &'ctx Context, fn_val: FunctionValue<'ctx>, set: RuntimeAttrSet) {
    if set.nounwind {
        apply_fn_attr(context, fn_val, AttrKind::Nounwind);
    }
    if set.noreturn {
        apply_fn_attr(context, fn_val, AttrKind::Noreturn);
    }
    if set.nofree {
        apply_fn_attr(context, fn_val, AttrKind::Nofree);
    }
    if set.nosync {
        apply_fn_attr(context, fn_val, AttrKind::Nosync);
    }
    if set.willreturn {
        apply_fn_attr(context, fn_val, AttrKind::Willreturn);
    }
    if set.returns_noalias {
        apply_return_attr(context, fn_val, AttrKind::Noalias);
    }
    if set.cold {
        apply_fn_attr(context, fn_val, AttrKind::Cold);
    }
    if let Some((elt, num)) = set.allocsize_args {
        apply_fn_allocsize(context, fn_val, elt, num);
    }
    if let Some(kind) = set.allockind {
        apply_fn_string(context, fn_val, attr::names::FN_ALLOCKIND, kind);
    }
    if let Some(family) = set.alloc_family {
        apply_fn_string(context, fn_val, attr::names::FN_ALLOC_FAMILY, family);
    }
    // The map onto the kernel spec owns the skip-the-default policy: an
    // effect that equals LLVM's implicit full read-write returns `None`,
    // so no redundant `memory(…)` is stamped.
    if let Some(effect) = set.memory {
        if let Some(spec) = attr::api::memory_effect_spec(effect) {
            apply_fn_memory_effect(context, fn_val, spec);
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

    // `axle_shared_alloc` returns the payload (16 bytes into the block), so
    // the allocator-model attributes are unsound — with them LLVM's O2
    // allocator passes drop the ctor init store (miscompile). It keeps only
    // `returns_noalias`. Re-adding any of the three fails here.
    #[test]
    fn shared_alloc_has_no_allocator_model_attrs() {
        let s = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::SHARED_ALLOC)
            .map(|(_, a)| *a)
            .expect("shared_alloc in catalog");
        assert!(s.returns_noalias, "shared_alloc must keep returns_noalias");
        assert!(s.allockind.is_none(), "shared_alloc must not carry allockind");
        assert!(s.alloc_family.is_none(), "shared_alloc must not carry alloc_family");
        assert!(
            s.allocsize_args.is_none(),
            "shared_alloc must not carry allocsize (payload offset ≠ block base)"
        );
    }

    #[test]
    fn unhandled_is_noreturn() {
        let u = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::UNHANDLED_EXCEPTION)
            .map(|(_, a)| *a)
            .expect("unhandled in catalog");
        assert!(u.noreturn);
        assert!(u.nounwind);
    }

    /// Every allocator entry carries `allocsize` so LLVM can
    /// reason about the returned buffer's size at the call site
    /// without re-deriving from the allocator body. Locks the
    /// invariant : a new allocator-shaped entry that forgets the
    /// flag fails this test.
    #[test]
    fn allocators_carry_allocsize() {
        let allocators = [
            (sym::MALLOC, (0, None)),
            (sym::CALLOC, (1, Some(0))),
            (sym::HUGE_ALLOC, (0, None)),
            (sym::HUGE_CALLOC, (1, Some(0))),
            // SHARED_ALLOC intentionally omitted — payload-offset return, no
            // allocator-model attrs (shared_alloc_has_no_allocator_model_attrs).
            (sym::ARENA_ALLOC_SLOW, (0, None)),
        ];
        for (name, expected) in allocators {
            let entry = CATALOG
                .iter()
                .find(|(s, _)| *s == name)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalog missing entry for {}", name));
            assert_eq!(
                entry.allocsize_args,
                Some(expected),
                "{} must carry allocsize({:?})",
                name,
                expected
            );
        }
    }

    /// `alloc-family` partitions the allocator graph so LLVM knows e.g. a
    /// `__axle_runtime_huge_alloc` return can't be `free`'d. Only base-pointer
    /// allocators carry it — `axle_shared_alloc` returns a payload offset and
    /// so carries none (see `shared_alloc_has_no_allocator_model_attrs`). Lock
    /// the partition here so a future allocator in the wrong family fails.
    #[test]
    fn allocators_carry_alloc_family() {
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
                Some(MemoryEffect::ReadOnly),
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
        assert_eq!(
            e.memory,
            Some(MemoryEffect::ReadOnly),
            "byte_len is a pure read"
        );
        assert!(e.willreturn, "byte_len is straight-line, always returns");
        assert!(e.nofree, "byte_len frees nothing");
        assert!(e.nounwind, "byte_len never unwinds");
        assert!(!e.returns_noalias, "byte_len returns an i64, not a pointer");
        assert!(e.allocsize_args.is_none(), "byte_len is not an allocator");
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
            assert_eq!(e.memory, Some(MemoryEffect::ReadOnly), "{s} is a pure read");
            assert!(e.willreturn, "{s} is straight-line, always returns");
            assert!(e.nofree, "{s} frees nothing");
            assert!(e.nounwind, "{s} never unwinds");
            assert!(!e.returns_noalias, "{s} returns an i32, not a pointer");
            assert!(e.allocsize_args.is_none(), "{s} is not an allocator");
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
        assert_eq!(e.memory, Some(MemoryEffect::InaccessibleMemRead));
        assert!(e.nofree, "the mark only reads counters");
        assert!(e.willreturn, "the mark is straight-line");
        assert!(e.allocsize_args.is_none(), "the mark is not an allocator");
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
            assert_ne!(e.memory, Some(MemoryEffect::InaccessibleMemRead), "{s}");
            assert_ne!(e.memory, Some(MemoryEffect::ReadOnly), "{s}");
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
                Some(MemoryEffect::ReadOnly),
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
        assert_eq!(a.allocsize_args, Some((0, None)), "size arg 0");
        assert_eq!(a.alloc_family, Some(attr::names::ALLOC_FAMILY_AXLE_FRAME));
        assert!(!entry(sym::SPAWN_ARGS_FREE).nofree, "free frees the frame");
        for s in &[sym::FUTURE_IS_DONE, sym::TASK_IS_ALIVE] {
            let e = entry(s);
            assert_eq!(e.memory, Some(MemoryEffect::InaccessibleMemRead), "{s}");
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
            Some(MemoryEffect::ArgAndInaccessibleMem),
            "create registers a frame and reaches no other memory"
        );
        assert_eq!(
            entry(sym::CORO_AWAIT).memory,
            None,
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
            assert_eq!(e.memory, None, "{s} is not a readonly query");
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
            n.allocsize_args.is_none(),
            "concat_n size is a sum, no allocsize"
        );
        assert!(
            binary.allocsize_args.is_none(),
            "binary concat has no allocsize"
        );
    }

    /// A blocking lock is not `willreturn`; `__axle_exit` is `noreturn`.
    #[test]
    fn lock_not_willreturn_exit_noreturn() {
        assert!(!entry(sym::MUTEX_LOCK).willreturn, "lock can block forever");
        assert!(entry(sym::EXIT).noreturn);
        // None of these synchronising / blocking helpers claim nosync.
        assert!(!entry(sym::MUTEX_LOCK).nosync);
        assert!(!entry(sym::REFCOUNT_INCREMENT).nosync);
    }
}
