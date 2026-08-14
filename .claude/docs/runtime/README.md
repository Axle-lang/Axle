# runtime — pre-loaded `.axle` modules

Two `.axle` modules loaded **before** any `std/*` so the exception cascade in `std/lang.axle` can extend `Exception` from here.

Source: `crates/4-runtime/axle_runtime/axle/`. Native shims: `crates/4-runtime/axle_runtime/native/`.

Both modules are auto-imported via `prelude.toml` — user code does not need a `use`.

## Modules

- [`console.md`](console.md) — `class Console` typed stdio
- [`lang.md`](lang.md) — root types (`Object` / `Exception` / `Closeable`)

## What `axle_runtime` ships (Rust side)

The `axle_runtime` crate produces `libaxle_runtime.a`, statically linked into every user binary by `axle_codegen::binary`. The Rust side is `.rs` files under `crates/4-runtime/axle_runtime/src/`, organised by taxonomy into the `mem/`, `concurrency/`, `ffi/`, `exception/` and `simd_dispatch/` directories (each mapped to a flat module name via a `#[path]` attribute in `lib.rs`), plus top-level `lib.rs` and `diag.rs`; the native class shims live under `crates/4-runtime/axle_runtime/native/`. Modules:

| Module | Role |
|---|---|
| `mem/arena.rs` | Thread-local bump allocator (64 KiB chunks, free-list, ≥2 MiB big-alloc fallback). `axle_arena_allocate`, `axle_arena_reset`, `axle_arena_reset_to_mark`, `axle_arena_free_all` (plus the `axle_arena_mark` / `axle_arena_cursor` / `axle_arena_chunk_base` / `axle_arena_chunk_end` addressing helpers). OOM raises `IllegalStateException` and returns null instead of aborting. |
| `mem/refcount.rs` + `mem/shared_obj.rs` | 16 B header `[strong: AtomicU32 \| weak: AtomicU32 \| size: u64]` (Arc/Weak model: strong drops the payload at 0, the block is freed when weak — which the strong refs hold one of — also reaches 0). `Acquire` fence on last drop; saturate-or-abort on overflow. Strong-count traffic lives in `mem/refcount.rs`: `axle_shared_alloc` / `axle_refcount_increment` / `axle_refcount_decrement`. `mem/shared_obj.rs` holds `axle_shared_free(ptr)` (reads the size back from the header so call sites don't thread it through) and the weak ops: `axle_shared_downgrade` (weak++), `axle_weak_upgrade` (CAS strong iff non-zero → ptr or null), `axle_weak_decrement` (weak--, dealloc block at 0). OOM in `axle_shared_alloc` raises `IllegalStateException`. Sema's `hir_analyses::thread_locality` proves, per class, that a `Shared<T>` handle never crosses a `spawn` boundary; codegen then emits a plain load/add/sub/store instead of the `atomicrmw` (+ last-drop fence) for that class's strong-count traffic — see [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md#thread_locality). |
| `concurrency/mutex.rs` | Re-entrant per-key mutex (`parking_lot::RawMutex` + owner-tid + reentries counter), **sharded**: the registry is `[Mutex<HashMap<usize, Entry>>; MUTEX_SHARD_COUNT]` (16 shards), the key routed to its shard by Fibonacci hashing (`shard_index` — multiply by the odd 64-bit golden-ratio constant, keep the top bits) rather than a bare mask, since heap-address keys cluster in their low bits under a fixed-stride allocator. Every `axle_mutex_lock` always registers a real per-key entry. `axle_mutex_lock` / `_unlock` / `_destroy`. |
| `concurrency/thread.rs` | OS thread world (`Task<T>`): `axle_thread_spawn(thunk, args)` runs a thunk on a fresh OS thread, `axle_thread_await` joins it (the consumption verb behind `t.join()`), `axle_task_is_alive` is the non-consuming peek. `axle_spawn_args_alloc` / `axle_spawn_args_free` box the argument struct that crosses the boundary — both delegate to `frame_pool` (thread-local recycling, fallback to the global allocator) so a tight `spawn` / `join` loop avoids repeated `malloc`/`free`. Also the home of the **per-thread** task registry (`TASKS`, a `thread_local!` `RefCell<TaskTable>` reached through `with_tasks`), the process-global handle allocator `next_handle` (`NEXT_HANDLE: AtomicI64`, from 1, aborts on wrap), the `THREADS_SPAWNED` latch (`threads_spawned` / `mark_threads_spawned`) the stdlib's collection handles read to skip locking while the process is provably single-threaded, and `teardown_coro_frame` — the SSOT that frees a coroutine frame's owned string fields and returns the block to `frame_pool` on every exit path. |
| `mem/frame_pool.rs` | Thread-local pool of recycled `spawn_args` / coroutine-frame blocks. `frame_pool::alloc(size)` pops a matching slab or falls back to `malloc`; `frame_pool::free(ptr, size)` pushes it back. Used by `axle_spawn_args_alloc/free` (thread world) and `axle_coro_create` / `Done`-cleanup (async world). Pool is thread-local so there is no contention; blocks that cross threads are reclaimed on the consuming thread. |
| `concurrency/task_table.rs` | Registry of the in-flight tasks **of one thread** (`TaskEntry`: `Thread` / `Coro` / `Done` / `Timer` / `Io` / `Offload`) — the instance lives in `thread.rs`'s `thread_local!` `TASKS`, so it is reached by a `RefCell` borrow, never a lock. Holds a `HashMap<i64, TaskEntry>` (FxHash-style hasher over the dense monotonic `i64` handle) plus three secondary indices (`runnable`, `timers`, `waiters`) that let the scheduler skip the full scan on each round — the `O(N)` → `O(active)` optimisation, over-complete by design (an index may hold a stale handle; the map lookup on consumption is the correctness check, never a precise-removal invariant). There is no IO index: "which fds fired" is answered by `io_poller`, and the reactor takes the entry by handle (`remove_io`). `insert_coro`, `insert_io`, `insert_timer`, `insert_plain` (a no-scheduling-index entry — `Thread` / `Offload`, driven by `is_finished` rather than a round) add entries; `insert_settled` / `insert_done` transition an entry to `Done`, waking its waiters. |
| `concurrency/coro/` + `concurrency/coro_scheduler.rs` + `concurrency/coro_round.rs` + `concurrency/io_poller.rs` | Async world (`Future<T>`): one cooperative **event loop per thread**, split into focused sub-modules. `coro/types.rs` — `CoroTask` (resume fn + owned frame), `StashedException`, `ResultDrop` (payload-release classification for a resolved handle), `RESUMING`/`PARK_DEP` thread-locals, `THREAD_POLL_TICK`. `coro/io.rs` — `IoPollable` trait (`interest` / `try_complete`), `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` (stdlib entry points for non-blocking socket ops). `coro/offload.rs` — `OffloadOutcome`, `register_offload` (blocking work queued to a bounded pool of `OFFLOAD_POOL_SIZE` = 4 **persistent** workers draining a `Mutex<VecDeque<Job>>`, libuv-style; a worker is reused across jobs and drains its exception slot around each one). `coro/consume.rs` — `axle_coro_await` (drives this thread's event loop until `handle` resolves), `axle_future_wait_for` (deadline-bounded drive behind `.timeout`), `axle_future_cancel` (runs the handle's `ResultDrop`), plus `try_consume` / `try_consume_raw`. `coro/join.rs` — the `await all` collector over a set of child futures (`axle_join_begin` / `_step` / `_take_raw` / `_finish`; wait-for-ALL, raise-first-by-array-order). `coro/mod.rs` — `axle_coro_create(resume, frame, size, str_offsets, n, result_kind, result_dtor)` (registers a state machine, ownership of the frame transfers to the table), `axle_timer_create`, `axle_future_is_done` (non-driving peek for the re-entry guard; records a `PARK_DEP` when seen during a resume). `io_poller.rs` is the reactor: one thread-local persistent `Poller` from the `polling` crate (epoll / kqueue / event ports / IOCP behind one API) with `arm` / `rearm` / `disarm` / `wait_ready` over oneshot registrations keyed by the future's handle. `coro_scheduler.rs` owns the reactor step (`advance_io_round`, `settle_io`) and the park (`park_idle` / `park_idle_until`, capped by `MAX_PARK` = 50 ms); the coroutine resume engine (`run_one_round`) lives in `coro_round.rs`. A throwing machine's in-flight exception is captured into `Done { exception }` and re-stashed via `__axle_throw` when its awaiter consumes the handle. |
| `exception/` | Class-table dispatch (`registry`, `slot`, `native_throw`, `panic`); `axle_native_throw`, `axle_unhandled_exception` (calls `arena_free_all` before exit). Two codegen-emitted trap helpers diverge by `std::process::exit(1)` instead of unwinding: `axle_panic_msg(msg)` prints a static NUL-terminated string (used for size/overflow/divide-by-zero guards), and `axle_panic_oob(index, len)` prints the offending index and length for a failed `arr[i]` bounds guard on a statically-sized array. |
| `mem/memory.rs` | `__axle_runtime_huge_alloc` (Linux THP path) + `__axle_runtime_huge_calloc` with zero-fill honoured, paired with `__axle_runtime_huge_free`. |
| `ffi/fs_shims.rs` | Cross-platform filesystem shims behind the pure-Axle `Path` (`std/io/path`). Seven `extern "C"` symbols: `axle_rt_path_kind` (0/1/2 = nothing/file/dir, symlinks followed), `axle_rt_path_mtime_ms` (epoch ms or −1), `axle_rt_mkdir`, `axle_rt_mkdirs`, `axle_rt_remove_recursive` (0 = success), and the out-buffer pair `axle_rt_getcwd` / `axle_rt_exe_path` (byte length written or −1, no NUL). Paths cross the boundary as NUL-terminated `i8*`. Bound Axle-side exactly once, in `axle_stdlib/axle/ffi/runtime.axle`. |
| `ffi/ffi.rs`, `ffi/marshal/` | C calling convention helpers (portable `axle_libc_std{out,err,in}` shims), type conversion (`AxleString` / `AxleException`). Every runtime-produced `string` (concat, `int`/`float`/`bool`/`char` → string, native returns, exception messages) goes through one `marshal::alloc_string` that writes the length-prefixed `[ i64 len \| bytes \| NUL ]` layout; `AxleString::len` routes through the O(1) header read `marshal::string_len::axle_string_byte_len`, `String.byteAt` through the bounds-checked `marshal::byte_at::axle_string_byte_at`, `String.length` through the UTF-8 scan `marshal::char_count::axle_string_char_count_prefix`, and `axle_string_free` releases the libc base at `ptr - STRING_HEADER_SIZE`. See [`../codegen/types/type-mapping.md`](../codegen/types/type-mapping.md) §"String representation". |
| `axle_native_lang` (module over `native/lang.rs`) | Native shims behind the `Object` / `Exception` user-facing classes. `Console` has no native module — its `static fn`s lower to libc (`puts` / `fputs` / `fflush`) directly. |
| `diag.rs` | Shared runtime-diagnostic primitives for `extern "C"` entry points: `diag_eprint` (a best-effort stderr write that never panics or unwinds across the C-ABI boundary) and `abort_with_diag` (that write followed by an unconditional `process::abort`) — the shape for an unrecoverable failure reached off a C-ABI entry point (CONV-023). |
| `simd_dispatch/` | Cross-platform CPU multi-versioning for `FMA` + horizontal reductions (`Sum` / `Max` / `Min`) on the four float shapes (`f32x4`, `f32x8`, `f64x2`, `f64x4`). `__axle_simd_init` probes `cpuid` (x86_64) or hard-codes the baseline (other arches), stores the best kernel per shape in a `static AtomicPtr<()>` with `Ordering::Release`, and each `__axle_simd_fma_*` / `__axle_simd_reduce_*_*` trampoline does one `Acquire` load + indirect call (the `Acquire` load pairs with the `Release` store so the kernel code the pointer refers to is visible). Codegen emits the init call from generated `main` only when `HirProgram::uses_simd` is `true`. |

Three embedded blobs:
- `RUNTIME_BITCODE` — `include_bytes!` of the bitcode compiled from `axle_runtime/axle/*.axle` by `build.rs`.
- `RUNTIME_METADATA` — bincode-serialised class definitions (merged with `STDLIB_METADATA` in `axle_cli::pipeline` behind a `OnceLock`).
- `RUNTIME_NATIVE_IR` — see "Native-IR-leaf fold" below.

Every `unsafe` block across `arena`, `refcount`, `memory`, `fs_shims`, `exception`, `mutex`, `ffi`, `thread`, `marshal` and `simd_dispatch` carries an explicit `// SAFETY:` comment documenting the invariants relied on (alignment, header presence, single-writer, …).

## Native-IR-leaf fold — inlining hot Rust leaves into user code

`libaxle_runtime.a` is an opaque staticlib boundary: a call from
generated user code into it is a real `call`, never inlined, even at
`-O ≥ 1`. A handful of one-line-of-work leaves pay that call overhead on
every `Shared<T>` retain/release and every string length read, so
`axle_runtime::RUNTIME_NATIVE_IR` (`crates/4-runtime/axle_runtime/src/lib.rs`,
`include!`d from `$OUT_DIR/native_ir_registry.rs`) carries each one's
name paired with a standalone textual-LLVM-IR blob, generated by
`build.rs` from its `NATIVE_IR_LEAVES` list via `rustc --emit=llvm-ir -O
-C panic=abort -C debug-assertions=no` for the host target:

- `axle_shared_free`, `axle_shared_downgrade`, `axle_weak_upgrade` (`mem/shared_obj.rs`)
- `axle_string_free` (`ffi/marshal/string_free.rs`)
- `axle_string_byte_len` (`ffi/marshal/string_len.rs`)
- `axle_string_byte_at` (`ffi/marshal/byte_at.rs`) — bounds-checked byte read, backing `String.byteAt`
- `axle_string_char_count_prefix` (`ffi/marshal/char_count.rs`) — UTF-8 codepoint count, backing `String.length`

`axle_codegen::Compiler::with_native_ir_leaves` folds every entry into
the user module as `available_externally` (target-features stripped),
gated to `-O ≥ 1` on a host target (the leaf's IR carries the host data
layout). LLVM then **inlines** each leaf at its call site instead of
crossing the `libaxle_runtime.a` boundary; the staticlib still carries
the real definition, so a call the pass manager does not inline resolves
against it normally — the `available_externally` import emits no
competing symbol. Because both the folded IR and the linked staticlib
body compile from the same Rust source, the inlined fast path and the
linked fallback can never drift apart.

`axle_weak_decrement` (`mem/refcount.rs`) is deliberately **excluded**
from this fold: with debug assertions off, its body reduces to the exact
same "null check, tail-call `release_weak`" shape as `axle_shared_free`.
Folding both in as `available_externally` would make them
byte-identical post-optimisation, and at `-O ≥ 2` LLVM's `mergefunc`
pass would then try to replace one with a `GlobalAlias` pointing at the
other — which the verifier rejects (`available_externally` is not a
definition an alias may target). `axle_weak_decrement` keeps calling the
linked staticlib body instead — correct, just not inlined.

This fold is **not** link-time optimisation: it merges standalone
per-function IR blobs one function at a time before the single
`default<OX>` New-Pass-Manager pipeline runs (`axle_codegen`'s
`Compiler::prepare_user_module` links `axle_stdlib::STDLIB_BITCODE` +
`axle_runtime::RUNTIME_BITCODE` verbatim, then imports the native-IR
leaves, before that optimisation pass ever runs). There is no LTO plugin
at the `lld` link step; `LINKER_LTO_O2` (`-Wl,-O2`) is lld's own
string/section-merging flag, not cross-module LTO.

## Linkage shape (R-08)

`axle_runtime` ships as `crate-type = ["staticlib", "rlib"]`.

- The `staticlib` half (`libaxle_runtime.a`) is linked into every user binary by `axle_codegen::binary` via `lld`.
- The `rlib` half is depended on by `axle_sema`, `axle_codegen`, `axle_cli` and `axle_stdlib` for shared type definitions (`AxleException`, `marshal::*`, class-name constants consumed by `axle_hir::stdlib_metadata`).

What R-08 forbids is _string-literaling runtime symbol names on the compiler side_: every such name flows through `axle_common::abi::*`.

## See also

- [`../memory/`](../memory/) — the model the runtime provides
- [`../stdlib/`](../stdlib/) — the rest of the standard library
