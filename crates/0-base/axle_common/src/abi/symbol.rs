//! LLVM symbol names (what the linker resolves to C implementations).
//!
//! Standard C functions use their standard names (malloc, free, etc.).
//! Axle-specific functions are prefixed with `__axle_` to avoid collisions.

// Standard C library symbols (use standard names)
pub const MALLOC: &str = "malloc";
pub const CALLOC: &str = "calloc";
pub const FREE: &str = "free";
/// libc `realloc` — the allocator entry a stamped
/// [`axle_hir::expr::HirReallocSource`] allocation routes through, so growing a
/// buffer can extend the block in place instead of copying it.
///
/// Deliberately **only** here and not in `fn_name`: that table is the
/// Axle-visible name space, and the stdlib already binds `realloc` through
/// `@link(symbol = …)`. Naming it twice gives one libc symbol two declaration paths,
/// which is exactly what `axle_internal_lint` `single-libc-binding` exists to prevent.
pub const REALLOC: &str = "realloc";
pub const MEMCPY: &str = "memcpy";
pub const MEMSET: &str = "memset";

/// Thread-local recycler for the `[ i64 len | bytes | NUL ]` string buffer
/// (`axle_runtime::string_cache`). Every string buffer in the language comes
/// from here and goes back through `axle_string_free`, which is what keeps both
/// ends on the same size classes — a block recycled into a class it is too
/// small for is a heap overflow, so the pairing is not optional.
///
/// Codegen's inlined clone fast path allocates through this rather than
/// [`MALLOC`], and stamps the same allocator attributes on it (`noalias`
/// return, `allocsize(0)`) so LLVM treats the result as fresh, non-aliasing
/// storage — the property inlining the clone rests on. Null on failure, the
/// same answer `malloc` gives, so an out-of-memory stays a raised
/// `IllegalStateException`.
pub const STRING_POOL_ALLOC: &str = "axle_string_pool_alloc";
/// The release half of [`STRING_POOL_ALLOC`]. `axle_string_free` calls it by a
/// literal of the same spelling — that module compiles standalone into an
/// inlinable IR leaf and cannot import this table — so a divergence between the
/// two is a link error, not a silent miscount.
pub const STRING_POOL_FREE: &str = "axle_string_pool_free";

// Counting stand-ins for the four libc allocator entries, defined in
// `axle_runtime::alloc_stats`. A `--alloc-stats` build redirects the linked
// module's allocator *declarations* onto these names, so the tally covers stdlib
// and runtime allocations as well as the user's; an ordinary build never names
// them and the linker drops them. Paired with the libc constants in
// `compiler::alloc_stats::ALLOC_STATS_REDIRECTS`, the one place the pairing lives.
pub const STATS_MALLOC: &str = "__axle_stats_malloc";
pub const STATS_CALLOC: &str = "__axle_stats_calloc";
pub const STATS_REALLOC: &str = "__axle_stats_realloc";
pub const STATS_FREE: &str = "__axle_stats_free";

// The huge tier is redirected too, and for a reason the libc four do not show:
// `__axle_runtime_huge_alloc` / `_huge_free` are *runtime* functions, so the
// `libc::malloc` / `libc::free` they perform happen inside the staticlib, where
// no module-level redirect sees them. Leaving them out makes an array-heavy
// program read as allocating and never freeing — misleading, not merely
// incomplete. `_huge_free` is handed the block's byte size, so the pair is the
// one place the counters learn how many bytes came back.
pub const STATS_HUGE_ALLOC: &str = "__axle_stats_huge_alloc";
pub const STATS_HUGE_CALLOC: &str = "__axle_stats_huge_calloc";
pub const STATS_HUGE_FREE: &str = "__axle_stats_huge_free";
// An array buffer's grow is a runtime function too (`BUFFER_REALLOC`): the
// `realloc` it performs happens inside the staticlib, so the libc `realloc`
// redirect never sees it.
pub const STATS_BUFFER_REALLOC: &str = "__axle_stats_buffer_realloc";

// The string-buffer recycler is an allocator like any other: counting the libc
// entries without it reports every one of its allocations as missing. An
// allocation the compiler routes somewhere new is not an allocation that stopped
// happening — a tool that says otherwise is worse than no tool.
pub const STATS_STRING_POOL_ALLOC: &str = "__axle_stats_string_pool_alloc";
pub const STATS_STRING_POOL_FREE: &str = "__axle_stats_string_pool_free";
// `axle_string_free` reaches the recycler from inside the staticlib, where the
// pool-free redirect cannot see it; the owned-string drop is redirected itself.
pub const STATS_STRING_FREE: &str = "__axle_stats_string_free";

// A thrown exception is a module `malloc` and its release is a runtime function
// (`EXCEPTION_FREE`): the `free` it performs happens inside the staticlib, so
// without this pair every caught exception reads as a leak.
pub const STATS_EXCEPTION_FREE: &str = "__axle_stats_exception_free";

// The typed printf family, stdout and stderr alike. Re-exported from
// [`super::fn_name`] rather than restated: the Axle-visible name and the
// linked symbol are the same string for this family, and two copies of it are
// a rename that lands on one side — a link failure at best, and the wrong
// entry point at worst.
pub use super::fn_name::{
    EPRINTF_0, EPRINTF_D, EPRINTF_F, EPRINTF_LD, EPRINTF_LU, EPRINTF_S, PRINTF_0, PRINTF_D,
    PRINTF_F, PRINTF_LD, PRINTF_LU, PRINTF_S,
};

// Axle runtime functions (prefixed with __axle_ to avoid collisions)
pub const EXIT: &str = "__axle_exit";
/// The `--alloc-stats` exit, which writes the tally before leaving.
///
/// A build without the flag never names it, and that is the point: the
/// reporter formats, formatting reaches the panic path, and a decision taken
/// at runtime instead of here leaves that chain linked into every binary.
pub const STATS_EXIT: &str = "__axle_stats_exit";
/// The three hooks a profiling build carries: one at every function's entry,
/// one on every clean exit, one where a `catch` takes control back.
///
/// [`PROF_ENTER`] takes the function's id and answers the shadow-stack depth to
/// return to; [`PROF_EXIT`] takes that depth back. A **depth** and not a plain
/// pop, because an exception leaves a function without running its exit hook.
/// [`PROF_CATCH`] takes the same depth at the entry of a `try`'s catch dispatch
/// and drops the frames the exception abandoned, keeping the catching
/// function's own: from there to its exit every call belongs under it, not
/// under the callee that threw.
///
/// Named here rather than spelled at the emission site for the reason every
/// other runtime symbol is (CONV-005): a rename on the runtime side has to
/// reach codegen mechanically.
pub const PROF_ENTER: &str = "__axle_prof_enter";
pub const PROF_EXIT: &str = "__axle_prof_exit";
pub const PROF_CATCH: &str = "__axle_prof_catch";
pub const SLEEP: &str = "__axle_sleep";
pub const NOW: &str = "__axle_now";

// Exception functions
pub const THROW: &str = "__axle_throw";

// Aligned heap allocator for arrays whose statically-known size
// is at least `HUGE_PAGE_MIN_BYTES`. Codegen emits a call to
// these instead of plain `malloc` / `calloc` so the runtime can
// route through `mmap(MAP_ANONYMOUS)` with `MADV_HUGEPAGE` on
// Linux, getting page-aligned regions the kernel will actually
// promote to 2 MiB huge pages on first touch. A large array then
// faults in per huge page instead of per 4 KiB page, which is the
// dominant wall-clock term on an allocation-heavy Linux run. On
// Windows / macOS the runtime falls through to libc.
pub const HUGE_ALLOC: &str = "__axle_runtime_huge_alloc";
pub const HUGE_CALLOC: &str = "__axle_runtime_huge_calloc";
/// Paired deallocator for [`HUGE_ALLOC`] / [`HUGE_CALLOC`]. Takes
/// `(ptr, size)` and self-routes on what the block **is** — the runtime
/// recorded every mapping it made, so a mapping is `munmap`ped and anything
/// else, including a libc block of a huge size, is `libc::free`d.
pub const HUGE_FREE: &str = "__axle_runtime_huge_free";
/// Grow of an array buffer: `(old_base, new_size) -> base`.
///
/// The `realloc_idiom` rewrite deletes the explicit copy and free, so the
/// grown block has to keep the old contents. A bare `libc::realloc` cannot: the
/// buffer may be a mapping of [`HUGE_ALLOC`], whose base libc never issued. The
/// runtime picks the door — `realloc`, or allocate-copy-release.
pub const BUFFER_REALLOC: &str = "__axle_runtime_buffer_realloc";
/// Re-export of the canonical huge-page threshold so call sites
/// that pull in the ABI module can read it without touching
/// `axle_common::limits` separately. Source of truth lives in
/// [`crate::limits::HUGE_PAGE_MIN_BYTES`].
pub use crate::limits::HUGE_PAGE_MIN_BYTES;

// Memory/ownership functions
/// The pre-inline bulk entry point, serving per-chunk through the
/// chunk's `legacy_cursor`. Codegen emits no call to it: an
/// `ArenaAlloc` lowers to an inlined bump of the cursor slot, with
/// only a full chunk dropping to [`ARENA_ALLOC_SLOW`].
pub const ARENA_ALLOCATE: &str = "axle_arena_allocate";
/// Whole-pool release — every chunk back to the freelist. Codegen
/// emits no call to it either: a scope rewind is [`ARENA_RESET_TO_MARK`],
/// which releases only down to the mark, and thread shutdown is
/// [`ARENA_FREE_ALL`].
pub const ARENA_RESET: &str = "axle_arena_reset";
/// Slow-path entry point — called by the inlined IR fast path
/// when the active chunk doesn't have room (or hasn't been
/// initialised yet). Signature:
///   `ptr axle_arena_alloc_slow(i64 size, ptr cursor, ptr base, ptr end)`
/// Writes back the new cursor / base / end through the three
/// output pointers (addresses of the codegen-emitted
/// `@axle_arena_cursor` / `@axle_arena_chunk_base` /
/// `@axle_arena_chunk_end` thread-local globals).
pub const ARENA_ALLOC_SLOW: &str = "axle_arena_alloc_slow";
/// Tear down every thread-local arena chunk (in-use + freelist +
/// big_allocs). Intended for end-of-program / thread-shutdown
/// teardown — unlike `ARENA_RESET` which just recycles chunks
/// for reuse, this releases the underlying allocations.
pub const ARENA_FREE_ALL: &str = "axle_arena_free_all";
/// The arena mark layout, as the runtime twin packs it for its own
/// callers: `(chunks_len << 48) | (bigs_len << 32) | (cursor & ARENA_MARK_CURSOR_MASK)`.
/// Codegen emits no call to this symbol — at the entry of a loop body
/// whose `ArenaAlloc` are provably iteration-local it packs the mark
/// from the five `@axle_arena_*` globals directly, and the mark feeds
/// the matching [`ARENA_RESET_TO_MARK`] at every exit edge of the body.
/// Signature : `u64 axle_arena_mark()`.
pub const ARENA_MARK: &str = "axle_arena_mark";
/// Rewind the arena to a previously-taken mark, releasing every
/// chunk and big allocation pushed since. Codegen passes the
/// addresses of the three fast-path TLS globals so the inlined
/// bump-pointer site keeps tracking the rewound active chunk.
/// Signature :
///   `void axle_arena_reset_to_mark(u64 mark, ptr cursor, ptr base, ptr end)`.
pub const ARENA_RESET_TO_MARK: &str = "axle_arena_reset_to_mark";

// ── Inlined arena fast-path globals ──
//
// These three LLVM thread-local globals are emitted by codegen
// (not by Rust) on first arena use within a module. They mirror
// the per-thread bump-pointer state that the slow path updates
// via output pointers. See `axle_runtime::arena` doc comment
// for the full state-machine.
//
/// `@axle_arena_cursor : i64` — bytes used in the active chunk.
pub const ARENA_CURSOR: &str = "axle_arena_cursor";
/// `@axle_arena_chunk_base : ptr` — start of the active chunk.
pub const ARENA_CHUNK_BASE: &str = "axle_arena_chunk_base";
/// `@axle_arena_chunk_end : i64` — `chunk_base + CHUNK_SIZE`,
/// cached so the fast-path bounds check is one load instead of
/// one load + one add.
pub const ARENA_CHUNK_END: &str = "axle_arena_chunk_end";

/// `@axle_arena_chunks_len : i64` — live chunk count mirroring the runtime's
/// `state.chunks.len()`, written by `axle_arena_alloc_slow` /
/// `axle_arena_reset_to_mark` and read inline by the mark/reset fast paths so
/// neither pays an FFI call.
pub const ARENA_CHUNKS_LEN: &str = "axle_arena_chunks_len";

/// `@axle_arena_bigs_len : i64` — live big-allocation count, the
/// `state.big_allocs.len()` twin of [`ARENA_CHUNKS_LEN`].
pub const ARENA_BIGS_LEN: &str = "axle_arena_bigs_len";
/// `void axle_arena_push_finalizer(ptr obj, ptr dtor)` — register one object's
/// destructor to run before the arena recycles the chunk it lives in.
///
/// What makes a resource-owning class arena-resident at all: a rewind is a bulk
/// free with no record of what lived in the chunks, so without this the
/// teardown is skipped. The list is not a record of every arena object — only a
/// class whose `Finalization` is not `Trivial` registers, so the rewind stays
/// O(chunks) for the plain-data case the arena exists for.
pub const ARENA_PUSH_FINALIZER: &str = "axle_arena_push_finalizer";

/// `i64 axle_arena_finalizers_len()` — the registration count, captured at a
/// scope's mark as the watermark its rewind hands back.
///
/// The finalizer half of the nesting contract: a frame runs what it registered
/// and none of its caller's. Not packed into the `mark` word, whose 16+16+32
/// bits are full — see [`ARENA_RUN_FINALIZERS_TO`].
pub const ARENA_FINALIZERS_LEN: &str = "axle_arena_finalizers_len";

/// `void axle_arena_run_finalizers_to(i64 watermark)` — run every registration
/// above `watermark`, most recent first, **before** the rewind that recycles
/// their storage.
///
/// Emitted only in a scope that allocated a finalizing object, so a program of
/// plain data pays no call and no comparison. Draining makes it idempotent, so
/// a normal exit and an unwind edge over the same watermark cannot double-run.
pub const ARENA_RUN_FINALIZERS_TO: &str = "axle_arena_run_finalizers_to";

/// `void axle_arena_ops_register(ptr blob_new, ptr save, ptr load, ptr release)`
/// — hand the runtime the four operations that make the arena globals relative
/// to the context that owns them, once per program.
///
/// The `@axle_arena_*` globals live on the LLVM side, out of the runtime's
/// reach, so the registered `save` / `load` pair ([`crate::abi::program_symbol`])
/// carries one context's arena out and another's back in. A runtime nothing
/// registered with (its own tests, an embedder) keeps a no-op table.
pub const ARENA_OPS_REGISTER: &str = "axle_arena_ops_register";

/// `ptr axle_arena_blob_alloc(i64 size)` — reserve the block one execution
/// context's arena blob lives in, aborting rather than answering null.
///
/// The runtime's own allocation, aligned to [`crate::limits::ALLOCATION_ALIGN`]:
/// a blob is a per-context cache outliving every counted allocation of the
/// program, so it never goes through the module's `malloc` the
/// `--alloc-stats` build counts. Pairs with [`ARENA_BLOB_FREE`].
pub const ARENA_BLOB_ALLOC: &str = "axle_arena_blob_alloc";

/// `void axle_arena_blob_free(ptr blob, i64 size)` — hand back a block of
/// [`ARENA_BLOB_ALLOC`]; `size` is the one the block was reserved with.
pub const ARENA_BLOB_FREE: &str = "axle_arena_blob_free";

pub const REFCOUNT_INCREMENT: &str = "axle_refcount_increment";
pub const REFCOUNT_DECREMENT: &str = "axle_refcount_decrement";
pub const SHARED_ALLOC: &str = "axle_shared_alloc";
/// Loop-invariant signed-division magic-multiply prep (`strength_reduce`).
/// Pure (`memory(none)`) so LLVM's LICM hoists it out of the loop.
pub const SDIV_MAGIC: &str = "axle_sdiv_magic";
pub const SHARED_FREE: &str = "axle_shared_free";
/// Weak-free last-strong-drop free: dealloc without the weak decrement.
pub const SHARED_DEALLOC: &str = "axle_shared_dealloc";
/// The per-thread block cache behind `axle_shared_alloc`; reached only through
/// the native-leaf fold, never emitted by codegen.
pub const SHARED_CACHE_ALLOC: &str = "axle_shared_cache_alloc";
/// Return of a block to [`SHARED_CACHE_ALLOC`]'s cache.
pub const SHARED_CACHE_FREE: &str = "axle_shared_cache_free";
/// `Shared<T>::downgrade()` — bump the weak count, return a `Weak<T>`.
pub const SHARED_DOWNGRADE: &str = "axle_shared_downgrade";
/// `Weak<T>` drop — release a weak ref, free the block when it was last.
pub const WEAK_DECREMENT: &str = "axle_weak_decrement";
/// `Weak<T>::upgrade()` — recover a `Shared<T>` if the payload is alive,
/// else null.
pub const WEAK_UPGRADE: &str = "axle_weak_upgrade";

/// Release the buffer behind an owned `AxleString` — back to the string-buffer
/// recycler ([`STRING_POOL_FREE`]), not to libc, and a no-op for a null pointer
/// or a static literal (the `from_rust`-shaped return of a `#[axle_native]`
/// shim). Codegen emits a call to this symbol at the scope-exit of
/// every binding that received such an owned string.
pub const STRING_FREE: &str = "axle_string_free";

/// Variadic string join — `axle_string_concat_n(parts: ptr, count: i64) ->
/// ptr`. `parts` addresses `count` consecutive borrowed `AxleString` handles;
/// the result is a freshly-allocated owned string (`sum(len)` bytes, one
/// allocation, each part copied once). Codegen emits it in place of the N-1
/// binary `__string_concat` calls when a flat `StringConcat` carries at least
/// [`crate::limits::STRING_CONCAT_VARIADIC_MIN_PARTS`] parts, turning the
/// O(N²) prefix recopy into a single O(N) pass.
///
/// The runtime owns the layout
/// (`axle_runtime::marshal::axle_string_concat_n`), so like [`STRING_FREE`]
/// the symbol lives here, not in the stdlib text module — its owned result is
/// released through the same `axle_string_free` drop path.
pub const STRING_CONCAT_N: &str = "axle_string_concat_n";

/// Duplicate a `string` — `axle_string_clone(s: ptr) -> ptr`. The source is
/// **borrowed** (its bytes are read, it is never freed); the result is a
/// freshly-allocated owned string released through the same
/// [`STRING_FREE`] path as every other owned buffer.
///
/// The runtime implementation of the [`crate::abi::fn_name::STRING_CLONE`]
/// builtin. `hir_passes::string_acquire` emits that builtin at a
/// container-mutator **call site**, so the container receives a payload no
/// caller still names; codegen inlines the copy and reaches this shim only on
/// its cold edges (`builtins::string_clone`).
///
/// In the runtime rather than open-coded in codegen because the allocation and
/// the length-header layout belong to `axle_runtime::marshal` — the same reason
/// [`STRING_CONCAT_N`] lives here.
///
/// A cloned literal loses [`crate::limits::STRING_STATIC_LEN_TAG`]: the copy
/// is a heap buffer, so it is freeable and the container's per-slot teardown
/// treats every element alike.
pub const STRING_CLONE: &str = "axle_string_clone";

/// Read the `i64` byte-length header of an owned / literal `AxleString`
/// in O(1) (a load at `ptr - 8`, not a `strlen` scan). Like
/// [`STRING_FREE`], the accessor lives in the runtime because the
/// runtime owns the string layout (`alloc_string`); stdlib text code
/// binds it via `@link(symbol = "axle_string_byte_len")`.
///
/// A pure read — writes nothing, frees nothing, never throws, always returns —
/// so its catalogue entry carries `readonly` (`memory(read)` in the IR), letting
/// the optimiser CSE the repeated header loads a `HashMap<string, V>` probe
/// issues and hoist the loop-invariant one.
pub const STRING_BYTE_LEN: &str = "axle_string_byte_len";

/// Bounds-checked byte read of an owned / literal `AxleString` at index
/// `i` (`-1` for a negative `i` or one at or beyond the string's length).
/// Like [`STRING_BYTE_LEN`], the accessor lives in the runtime because it
/// owns the string layout; stdlib text code binds it via
/// `@link(symbol = "axle_string_byte_at")`. Backs `String.byteAt` — the
/// primitive every hand-rolled parser (CSV / JSON / base64) scans through.
///
/// A pure read — writes nothing, frees nothing, never throws, always
/// returns — so its catalogue entry carries `readonly`.
pub const STRING_BYTE_AT: &str = "axle_string_byte_at";

/// UTF-8 codepoint count of the byte prefix `[0, byte_end)` of an owned /
/// literal `AxleString` (continuation bytes `0b10xxxxxx` excluded,
/// saturated to `i32::MAX`). Like [`STRING_BYTE_LEN`], the accessor lives
/// in the runtime; stdlib text code binds it via
/// `@link(symbol = "axle_string_char_count_prefix")`. Backs `String.length` /
/// `indexOf` / `substring`'s character-offset maths. A pure read, so its
/// catalogue entry carries `readonly`.
pub const STRING_CHAR_COUNT_PREFIX: &str = "axle_string_char_count_prefix";

// Synchronization.
pub const MUTEX_LOCK: &str = "axle_mutex_lock";
pub const MUTEX_UNLOCK: &str = "axle_mutex_unlock";
/// `axle_mutex_destroy(lock_ptr) -> void` — remove a lock's
/// runtime registry entry so the per-key `HashMap` doesn't grow
/// unbounded over the program's lifetime. Idempotent: a destroy
/// on an unknown key is a silent no-op.
pub const MUTEX_DESTROY: &str = "axle_mutex_destroy";

// Exception runtime. Post-call polling model — `__axle_throw`
// stashes (ptr, class_id) into thread-locals and returns
// normally; codegen emits a `axle_has_exception` check after
// every call inside a may-throw function. `axle_take_exception`
// /`axle_current_exception_class_id` feed the catch dispatch;
// `axle_unhandled_exception` is the terminal abort path called
// by the codegen epilogue when an exception escapes `main`.
pub const HAS_EXCEPTION: &str = "axle_has_exception";
pub const TAKE_EXCEPTION: &str = "axle_take_exception";
pub const CURRENT_EXCEPTION_CLASS_ID: &str = "axle_current_exception_class_id";
pub const UNHANDLED_EXCEPTION: &str = "axle_unhandled_exception";
/// `axle_panic_msg(*const u8) -> !` — print + abort. Pairs
/// with `fn_name::PANIC_MSG`.
pub const PANIC_MSG: &str = "axle_panic_msg";
/// `axle_panic_oob(i64 index, i64 len) -> !` — array-bounds trap,
/// emitted by the `arr[i]` guard. Pairs with `fn_name::PANIC_OOB`.
pub const PANIC_OOB: &str = "axle_panic_oob";
/// `axle_panic_narrow(i64 value, i64 lo, i64 hi, i64 unsigned) -> !` — the
/// trap a `narrowChecked<T>(x)` emits when `x` is not a `T`. Names the value
/// and the window it missed.
///
/// `unsigned` says how to read the three words — bit 0 for the value, bit 1 for
/// the window — since a `u64` bound does not fit an `i64` and would print
/// negative. Pairs with `fn_name::PANIC_NARROW`.
pub const PANIC_NARROW: &str = "axle_panic_narrow";

/// `axle_register_exception_class(name_ptr, class_id) -> void` — binds one
/// `(name → id)` pair for native FFI throws. Codegen does not emit it: `main`'s
/// prologue registers its classes through [`REGISTER_EXCEPTION_CLASSES`]; this
/// singular form stays for Rust-side callers.
pub const REGISTER_EXCEPTION_CLASS: &str = "axle_register_exception_class";
/// `axle_register_exception_classes(table_ptr, count) -> void` — the whole
/// `(name_ptr, class_id)` table of `main`'s prologue in one call, so a program
/// pays one call and one array global for its exception classes rather than
/// one of each per class.
pub const REGISTER_EXCEPTION_CLASSES: &str = "axle_register_exception_classes";
/// `axle_native_throw(class_name_ptr, message_ptr) -> void` —
/// catchable throw entry point for native FFI code. Looks up
/// the class id from the registry, allocates a placeholder,
/// and hands off to `__axle_throw`.
pub const NATIVE_THROW: &str = "axle_native_throw";

/// `axle_exception_free(ptr) -> void` — free a consumed exception object.
/// Codegen emits one call on a `catch (e)` handler's normal-completion edge
/// (the catch binding is the caught object's single owner); the runtime
/// discard paths (`Future::all` non-first child, a cancelled future) reach the
/// same free directly. Null- and native-placeholder-safe, so a non-class
/// throw or a cross-call stdlib throw is a no-op.
///
/// Reached directly by this `symbol::*` constant (no `fn_name` key), so it is
/// not a `runtime_fn` row.
pub const EXCEPTION_FREE: &str = "axle_exception_free";

// Thread handle ABI — the OS-thread backing. Uniform `i64` handle +
// `i64`-widened return so every target fits the same
// `i64 (*mut u8) -> i64` thunk signature.
/// `axle_thread_spawn(thunk_ptr, args_ptr, reclaim_ptr) -> i64` — launch an
/// OS thread, returning its handle. `i64` is the uniform handle/result ABI,
/// not a typed overload. `reclaim_ptr` is what the entry calls on `args_ptr`
/// when the platform refuses the thread; null for a launch with no argument.
pub const THREAD_SPAWN: &str = "axle_thread_spawn";
/// `axle_thread_create(thunk_ptr, args_ptr, reclaim_ptr) -> i64` — prepare
/// an OS thread without starting it, returning its handle; `Thread.run()`
/// starts it. Same ABI as [`THREAD_SPAWN`]: the reclaim is kept with the
/// prepared thread for the refusal its `run()` may meet.
pub const THREAD_CREATE: &str = "axle_thread_create";
/// `axle_task_is_alive(handle) -> bool` — non-consuming liveness peek
/// on a task handle: `true` while the handle has not settled (a running
/// worker, a parked task, a live coroutine, an armed timer), `false` once
/// it settled or the handle was already consumed. Backs `t.isAlive()`.
///
/// Not the negation of [`CORO_IS_DONE`], the re-entry guard's readiness
/// question: a handle absent from this thread's table is "not done" to the
/// guard, yet answers `true` here when it names the task doing the asking.
pub const TASK_IS_ALIVE: &str = "axle_task_is_alive";

// Stackful task ABI. A task suspends mid-function on a stack the runtime
// owns, so its body needs no state-machine rewrite. Same `i64` handle
// space and widened result as the other backings.
/// `axle_task_spawn(entry, arg) -> i64` — mint a task over a fresh stack
/// and return its handle. `entry` is the same `i64 (*mut u8)` thunk shape
/// the thread spawn takes; the runtime recopies what it needs onto the new
/// stack, so `arg` is read before this returns.
pub const TASK_SPAWN: &str = "axle_task_spawn";
/// `axle_task_spawn_releasing(entry, arg, result_kind, result_dtor, reclaim)
/// -> i64` — [`TASK_SPAWN`], plus the release of the task's result should
/// nobody consume it (a `.timeout` that gave up on the handle): an
/// `SLOT_DROP_*` discriminant and the class destructor beside it, null when
/// there is none — the pair `axle_coro_create` takes for a coroutine's result.
///
/// `reclaim` is what the entry calls on `arg` when it refuses to host the
/// task; null for a launch with no argument.
pub const TASK_SPAWN_RELEASING: &str = "axle_task_spawn_releasing";
/// `axle_await(handle) -> i64` — suspend until the handle resolves and
/// return its widened result. Chosen by the caller, not the handle: a task
/// parks and its carrier runs the others; a frame with no task to park
/// (`main`, a thread body) drives the carrier's step itself, which is what
/// keeps `main` synchronous.
///
/// Raises `IllegalStateException` on an unknown, already-awaited or thread
/// handle.
pub const AWAIT: &str = "axle_await";

// Coroutine ABI: a machine and the runtime that drives it. A coroutine handle shares
// the task table with a thread handle and a stackful task handle; the
// entry kind decides which verb is legal (`join` → thread entry,
// `await` → coroutine or stackful entry).
/// `axle_coro_create(resume_ptr, frame_ptr, frame_size, frame_drops,
/// frame_drop_count, result_kind, result_dtor) -> i64` — register a
/// coroutine, which runs nothing until [`CORO_START`]: `resume` is the state-machine
/// (`i64 (*mut u8)`), `frame` the heap frame whose word 0 is the `__state`
/// field. `frame_drops` / `frame_drop_count` describe the per-slot release
/// shapes for an early drop, `result_kind` and `result_dtor` the settled
/// result's.
///
/// Ownership of the frame transfers to the task table; it is torn down exactly
/// once — by the loop when the machine finishes or throws, or by
/// [`CORO_CANCEL`] when it is dropped unfinished.
pub const CORO_CREATE: &str = "axle_coro_create";
/// `axle_coro_start(handle) -> void` — run the first segment of the coroutine
/// [`CORO_CREATE`] just registered, on the caller's stack, up to its first
/// wait. The outcome (a result, a raised exception, or a parked machine) is
/// filed under `handle`; nothing is raised at the call.
pub const CORO_START: &str = "axle_coro_start";
/// `axle_coro_launch(resume_ptr, frame_ptr, frame_size, frame_drops,
/// frame_drop_count, result_kind, result_dtor, handed_block, reclaim) -> i64`
/// — launch a state machine as a task with no stack of its own. The first
/// seven are [`CORO_CREATE`]'s; unlike it followed by [`CORO_START`], nothing
/// of the body runs on the caller's stack, and a peer carrier may take the
/// machine before this returns.
///
/// `reclaim` is called on `handed_block` once the machine is over, or when the
/// launch is refused; both are null when no argument is owed a release.
pub const CORO_LAUNCH: &str = "axle_coro_launch";
/// `axle_coro_await(handle) -> i64` — drive the event loop until the
/// handle resolves and return the widened result. The coroutine engine
/// behind the `axle_await` door; codegen calls it directly only from a
/// `spawn f()` thunk, where the just-created coroutine is driven on
/// the task's own stack. Raises `IllegalStateException` on an unknown /
/// consumed / thread handle.
pub const CORO_AWAIT: &str = "axle_coro_await";
/// `axle_coro_is_done(handle) -> bool` — non-driving readiness
/// peek: `true` once consuming the handle would not block. The compiler's
/// re-entry guard is a call to it (the machine yields while it answers
/// `false`).
pub const CORO_IS_DONE: &str = "axle_coro_is_done";
/// `axle_coro_is_done_by(handle, deadline) -> bool` — the re-entry guard of a
/// wait with a deadline: `true` once the handle is ready or the deadline, an
/// `axle_deadline`, has passed. While it answers `false` the machine is owed a
/// wake by both.
pub const CORO_IS_DONE_BY: &str = "axle_coro_is_done_by";
/// `axle_coro_wait_until(handle, deadline) -> bool` — wait until the handle
/// resolves (`true`) or the deadline hits (`false`, handle untouched), on
/// any `Future<T>` backing, parking or driving as [`AWAIT`] does. Backs
/// `timeout`.
///
/// An OS-thread handle raises `IllegalStateException` and answers
/// `true`, so the raise rides the consume edge instead of being overwritten by
/// a `TimeoutException`.
pub const CORO_WAIT_UNTIL: &str = "axle_coro_wait_until";
/// `axle_coro_cancel(handle) -> void` — give up on a future: a task runs on to
/// its end and its outcome is released, a pending timer or IO wait is dropped.
pub const CORO_CANCEL: &str = "axle_coro_cancel";
/// `axle_raise_timeout() -> void` — stash a `TimeoutException` in the
/// thread exception slot (registry-resolved class id). Emitted on the
/// expiry path of `t.timeout(ms)`; the post-call poll then routes
/// it to an enclosing `catch` or propagates it.
pub const RAISE_TIMEOUT: &str = "axle_raise_timeout";
/// `axle_join_begin(handles_ptr, count, elem_kind, elem_dtor) -> ptr` —
/// allocate the opaque join collector that persists across the join
/// coroutine's suspensions, at the join's creation.
///
/// It takes ownership of the `Future<T>[]` buffer, and `elem_kind` /
/// `elem_dtor` is the element's release pair (a `SLOT_DROP_*` discriminant
/// and a class destructor), the shape [`CORO_CREATE`] takes for a result.
/// Paired with [`JOIN_FINISH`], which reclaims it on a terminal step.
pub const JOIN_BEGIN: &str = "axle_join_begin";
/// `axle_join_step(collector) -> i64` — one **non-driving** collection pass:
/// `try_consume` each not-yet-collected child in array order, advancing the
/// cursor over the ready ones. On the first child still pending it records
/// that child as this coroutine's park dependency and returns
/// [`JOIN_STEP_PENDING`] so the join suspends (the ordinary top-level event
/// loop then advances the child, and settling it re-queues the join).
///
/// When every child has settled it returns [`JOIN_STEP_DONE`], or
/// [`JOIN_STEP_THREW`] if any completed exceptionally. Never re-enters the
/// scheduler — a re-entrant drive deadlocks.
pub const JOIN_STEP: &str = "axle_join_step";
/// `axle_join_count(collector) -> i64` — how many children the join collected,
/// the length of the buffer [`JOIN_RESULTS`] exposes.
pub const JOIN_COUNT: &str = "axle_join_count";
/// `axle_join_results(collector) -> ptr` — on [`JOIN_STEP_DONE`], the collected
/// raw `i64` results, [`JOIN_COUNT`] of them, that codegen narrows per element
/// to the stamped type `T`.
///
/// The collector keeps owning the buffer, so nothing frees it on the caller's
/// side; calling this hands the values on, and the collector's release skips
/// them from then on.
pub const JOIN_RESULTS: &str = "axle_join_results";
/// `axle_join_finish(collector) -> void` — reclaim the collector; a
/// first-by-order exception it still holds is re-stashed into this thread's slot
/// first, so the join-resume's post-call poll routes it to an enclosing `catch`
/// or propagates it (wait-for-all, raise-first). Backs `Future::all`.
pub const JOIN_FINISH: &str = "axle_join_finish";
/// `axle_spawn_args_alloc(size) -> ptr` — untyped heap alloc for the
/// spawn args struct. Pairs with [`SPAWN_ARGS_FREE`].
pub const SPAWN_ARGS_ALLOC: &str = "axle_spawn_args_alloc";
/// `axle_spawn_args_free(ptr, size) -> void` — release the args struct
/// emitted by [`SPAWN_ARGS_ALLOC`].
pub const SPAWN_ARGS_FREE: &str = "axle_spawn_args_free";

/// Prefix used for the internal-linkage thunks generated by
/// `spawn fn(args...)`. Each site emits a unique thunk named
/// `{SPAWN_THUNK_PREFIX}{idx}` that unpacks the heap args struct and calls
/// the real target.
pub const SPAWN_THUNK_PREFIX: &str = "__axle_spawn_thunk_";

/// Build the spawn thunk symbol for a given spawn-site index.
pub fn spawn_thunk_name(idx: u32) -> String {
    format!("{}{}", SPAWN_THUNK_PREFIX, idx)
}

/// Prefix of the internal-linkage functions that give a refused launch's
/// arguments back: `{SPAWN_RECLAIM_PREFIX}{idx}` unpacks the argument block,
/// frees it and releases what the worker would have released, for a launch the
/// runtime answered no handle to.
pub const SPAWN_RECLAIM_PREFIX: &str = "__axle_spawn_reclaim_";

/// Build the refused-launch reclaim symbol for a given index.
pub fn spawn_reclaim_name(idx: usize) -> String {
    format!("{}{}", SPAWN_RECLAIM_PREFIX, idx)
}

/// Prefix of the internal-linkage functions that release what a launch handed
/// over: `{SPAWN_RELEASE_PREFIX}{idx}` drops each co-owned reference and
/// releases each transferred value. The worker thunk calls it once its target
/// has returned, and the reclaim of a refused launch calls the same one.
pub const SPAWN_RELEASE_PREFIX: &str = "__axle_spawn_release_";

/// Build the handed-arguments release symbol for a given index.
pub fn spawn_release_name(idx: usize) -> String {
    format!("{}{}", SPAWN_RELEASE_PREFIX, idx)
}

/// Prefix used for the internal-linkage "join-resume" functions generated
/// by `Future::all(futures)`. Each call site emits one
/// unique resume function (named `{JOIN_RESUME_PREFIX}{idx}`) that steps
/// the runtime collector, suspends while a child is pending, and narrows the
/// collected raw results to the stamped element type — the same
/// per-call-site-synthesis precedent as [`SPAWN_THUNK_PREFIX`].
pub const JOIN_RESUME_PREFIX: &str = "__axle_join_resume_";

/// Build the join-resume symbol for a given call-site index.
pub fn join_resume_name(idx: u32) -> String {
    format!("{}{}", JOIN_RESUME_PREFIX, idx)
}

/// Prefix for the env-leading adapters synthesised when a bare named
/// function is taken as a first-class value.
///
/// A named `fn` has no `env` parameter in its real signature, but every
/// function *value*'s code pointer must take the uniform env-leading ABI — so
/// codegen emits one internal `{ret}(ptr env, params…)` adapter per
/// named-function target that ignores `env` and tail-calls the real function.
/// Keyed by the target's `FunctionId` so the adapter is emitted at most once.
pub const FNVAL_ADAPTER_PREFIX: &str = "__axle_fnval_adapter_";

/// Build the env-leading adapter symbol for a named function taken as a
/// value, keyed by its `FunctionId`.
pub fn fnval_adapter_name(fid: u32) -> String {
    format!("{}{}", FNVAL_ADAPTER_PREFIX, fid)
}

/// Prefix for the internal-linkage functions that release an owned `T[]` held
/// by a coroutine frame slot or by a result nobody consumes. The destructor word
/// beside the release names one ([`super::SLOT_DROP_ARRAY`]); it walks the elements the
/// array owns and frees the buffer, so the runtime needs to know neither.
pub const ARRAY_DROP_THUNK_PREFIX: &str = "__axle_array_drop_";

/// Build the array-release symbol for a given index.
pub fn array_drop_thunk_name(idx: u32) -> String {
    format!("{}{}", ARRAY_DROP_THUNK_PREFIX, idx)
}

// ── SIMD multi-version dispatch (see `axle_runtime::simd_dispatch`).
//
// Codegen emits a `call` to the matching trampoline for a
// `HirCallTarget::VectorBuiltin` whose exact answer needs a CPU-specific
// kernel: the fused multiply-add on a target compiled without FMA. The
// trampolines load a function pointer initialised at startup by
// [`SIMD_INIT`] and tail-call the best variant for the host CPU.
//
// ABI: pointer-based, `(a*, b*, c*, out*)` for FMA, `(in*, out*)` for the
// vector math kernels. Buffer size is implied by the `<elem, lanes>` suffix
// encoded in the symbol name.

/// Entry point called as the first statement of generated `main`.
pub const SIMD_INIT: &str = "__axle_simd_init";

/// `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)` — fused
/// multiply-add trampoline. Currently wired for f32x4 / f32x8 /
/// f64x2 / f64x4; build the name with [`simd_fma_symbol`].
pub fn simd_fma_symbol(elem_tag: &str, lanes: u32) -> String {
    format!("__axle_simd_fma_{}x{}", elem_tag, lanes)
}

/// `__axle_simd_<op>_<elem>x<lanes>(in*, out*)` — a vector math kernel:
/// the routine the loop vectoriser is told to call for a whole vector of
/// `sinf` or `cosf` arguments. `op_tag` is `"sin"` or `"cos"`.
pub fn simd_math_symbol(op_tag: &str, elem_tag: &str, lanes: u32) -> String {
    format!("__axle_simd_{}_{}x{}", op_tag, elem_tag, lanes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These builders produce linker-visible symbols the runtime
    /// exports under the same spelling — a drifted format string links
    /// against nothing (or the wrong kernel).
    #[test]
    fn test_symbol_builders_produce_the_documented_spellings() {
        assert_eq!(spawn_thunk_name(3), "__axle_spawn_thunk_3");
        assert!(spawn_thunk_name(0).starts_with(SPAWN_THUNK_PREFIX));
        assert_eq!(spawn_reclaim_name(4), "__axle_spawn_reclaim_4");
        assert!(spawn_reclaim_name(0).starts_with(SPAWN_RECLAIM_PREFIX));
        assert_eq!(spawn_release_name(5), "__axle_spawn_release_5");
        assert!(spawn_release_name(0).starts_with(SPAWN_RELEASE_PREFIX));
        assert_eq!(fnval_adapter_name(7), "__axle_fnval_adapter_7");
        assert!(fnval_adapter_name(0).starts_with(FNVAL_ADAPTER_PREFIX));
        assert_eq!(array_drop_thunk_name(2), "__axle_array_drop_2");
        assert!(array_drop_thunk_name(0).starts_with(ARRAY_DROP_THUNK_PREFIX));
        assert_eq!(simd_fma_symbol("f32", 4), "__axle_simd_fma_f32x4");
        assert_eq!(simd_math_symbol("sin", "f32", 4), "__axle_simd_sin_f32x4");
    }
}
