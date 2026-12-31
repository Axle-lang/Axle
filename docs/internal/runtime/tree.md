# The runtime crates — module inventory

**What.** The file inventory of the three runtime crates that ship beside a
compiled program. **Why.** A file that grows in the runtime is a file in every
binary, so the sizes are kept visible. **How.** The full tree is generated and
gated by `axle_doccheck`, and the sections around it name each crate's role.

Every file of the three crates that ship beside a compiled program — the
runtime, the TLS stack, and the reactor — with its line count, so the size of
each is read rather than guessed. For `axle_runtime` that is its `src/` tree and
its `axle/` semantics roots; the two smaller crates carry a `src/` tree each.

[`README.md`](README.md) says what the runtime holds and how the four archives
are built; this page states the trees it describes, counted. The two smaller
crates are inventoried beside it because a compiled program links all three,
and a file that grows there is a file in every binary.

## Why three crates for one runtime

The four archives a compiled Axle program links are a **set**, declared once in
`axle_common::abi::libraries` and held whole by
`check_staticlib_set_is_complete.sh`. This page counts the three that are not
`axle_stdlib`, which has [its own](../stdlib/tree.md). They are separate
archives because a
Rust `staticlib` fuses a crate's codegen units into one **object**, and the
linker's unit of inclusion is the object: anything sharing an object with a
symbol a program needs is linked whether or not the program reaches it. The
split is what keeps each crate's contents out of a program that names none of
its symbols.

- **`axle_runtime`** is the object every program links: the allocators, the
  refcount header, the two concurrency worlds, the exception slot, the C-ABI
  shims.
- **`axle_reactor`** holds the operating system's event queue. It is a crate
  because the queue crate (`polling`) reaches `std`, and a `std` symbol left
  undefined in the runtime's own object is followed by the linker into `std`'s
  whole codegen unit in every program — the panic hook, the DWARF backtrace
  reader, the symbol demangler. Reached across a C boundary by symbol instead
  (`axle_runtime::io_poller` declares the entry points and nothing else), it is
  invisible to the runtime's dependency graph, which is what lets that graph name
  no `std` at all. The same boundary makes the queue swappable: a hand-written
  epoll / kqueue / IOCP replaces this crate and nothing in the runtime.
- **`axle_tls`** is TLS for `https://` — rustls over the compiled-in
  `webpki-roots` anchors. A crate so a program that speaks only `http://` links
  none of it, and it goes **last** on the link line: it carries its own
  `__rust_alloc` shim, and the linker takes the first definition it meets, so
  with the stdlib and the runtime ahead of it the libc allocator
  `axle_runtime` installs wins and this crate's shim is never pulled.

The dependency edge runs one way. None of the three depends on `axle_sema` or
`axle_codegen`: the compiler writes the symbol, the runtime defines it.

## Who owns which symbol

Every `__axle_*` the compiler emits is read from a constant in
`axle_common::abi`, never spelled at the emission site (R-08); the runtime
spells the same name as the `#[no_mangle]` identifier that publishes it. The
module is split by **who reasons about the name**: `symbol::*` is the LLVM
externs codegen declares, `fn_name::*` the names sema reasons about (builtin
dispatch, `throws` matching), `stdlib_symbol::*` the mangled stdlib set,
`libraries::*` the four archive stems and their `AXLE_*` path overrides,
`host_symbol::*` a symbol the runtime itself resolves by name at build time.

`abi::RUNTIME_FUNCTIONS` is the table codegen's `declare_runtime` reads a
symbol's `FunctionType` off, so a call site cannot state a shape the callee does
not have; `abi::resolve_symbol` is the Axle-name → LLVM-symbol lookup derived
from it. [`contract_tests.rs`](/crates/0-base/axle_common/src/contract_tests.rs)
locks what a `const` assert cannot reach — every row round-trips, names and
symbols are unique, the non-libc symbols carry the runtime prefix. Whether the
runtime's own `#[no_mangle]` spelling still agrees with the constant is held by
the **linker**, not by a test: a drifted constant is an undefined symbol, so the
build fails rather than mislinking.

## The `no_std` seam

The crate's production code names none of
`std::{env, fs, io, net, process, thread, time}`. Each is an entry point whose
body reaches `panic!`, and the staticlib fuses to one object, so a single
undefined symbol here loads `std`'s unit into every compiled program — a
`fn main() { return 0; }` paying for a clock it never reads. Each has a seam
instead: `ffi/os_time.rs`, `ffi/os_sleep.rs`, `ffi/os_env.rs`,
`ffi/process_env/`, `ffi/process_args/`, `ffi/fs_shims/`,
`concurrency/thread/os_thread.rs`, `concurrency/sync/platform/*.rs`, `diag.rs`, `halt.rs`.
The platform policy lives in the two `sys` blocks of each seam and nowhere else,
which is what `check_platform_cross.sh` holds; `axle_internal_lint`'s
`std-in-runtime-leaf` rule carries **no allowlist**, so a new need extends a
seam rather than granting an exception. The property is a ratchet rather than a
measurement: nothing about the binary moves until the *last* edge goes, so a
re-introduced `std::fs::read` restores the whole floor while every size check
stays green.

The same edge is why the crate hand-rolls its own locks instead of taking a
locking crate. A general one needs a first-use gate, the gate is a `Once`, and
`Once` is a `std` symbol in exactly the object above. `concurrency/sync/`'s
primitives are `const`-constructible, so a registry can be a `static` with no
gate — and `sync` is `pub` because `axle_stdlib`'s natives take them too (a
second lock implementation in the archive set is a second crate reaching `std`).

## What this crate does not hold

- **Placement.** Sema stamps the tier on the HIR and codegen calls the symbol;
  the runtime provides the symbol for the tier it was handed, and nothing here
  decides which tier that is ([`modules/memory.md`](modules/memory.md)).
- **The models.** `mem/` and `concurrency/` implement decisions taken in
  [`../memory/`](../memory/README.md) and
  [`../concurrency/`](../concurrency/README.md); the SIMD dispatch tables are
  documented with [`../simd/`](../simd/README.md).
- **Facts about the host.** `host/` answers what belongs to the machine running
  the program, where a compile-time constant would answer with the build
  machine. Every query there is total (a value or a documented sentinel, never a
  failure) and cached for the process, with no initialisation to sequence —
  which is what separates it from `simd_dispatch`'s tables.

## Limits

- **The staticlib is an opaque boundary.** A call from generated code into it is
  a real `call`, never inlined, except the handful of leaves the native-IR fold
  reaches ([`modules/native-ir-leaves.md`](modules/native-ir-leaves.md)). There
  is no LTO plugin at the `lld` link step.
- **An allocation made inside the staticlib is invisible to `--alloc-stats`.**
  The redirect renames module-level declarations, and Rust inside the archive
  makes no such call: the arena's chunks, `Shared<T>`'s blocks, the frame
  pool's blocks and task stacks stay uncounted, and a program made only of them
  reports a zero tally.
- **The huge tier is Linux-only.** Every other platform, and every
  under-pressure fallback, returns a libc pointer. That is why the huge free
  consults the mapping registry rather than trusting the size it was handed.
- **The recycler's class agreement is unenforced across the boundary.** A block
  allocated with one total and freed into a rounding class hands the next caller
  fewer bytes than the class promises; both ends go through the cache, or
  neither, and nothing in the type system checks it.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave a block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module; a block walked for `.axle`
counts raw lines, since the language has no `#[cfg(test)]`. `[test]` marks a
file its parent declares under `#[cfg(test)] mod …`, listed with its raw lines
so its size is visible without being counted. Files come first in name order,
then subdirectories. One block per directory, in the order the registry
declares them.

`axle_runtime/src` — the object every program links:

```
src/
  diag.rs                                    183
  embedded.rs                                 33
  halt.rs                                     52
  hash.rs                                     91
  lazy_slot.rs                               109
  lib.rs                                     463
  stackfmt.rs                                115
  strength_reduce.rs                         138
  test_support.rs                             18
  thread_teardown.rs                         101
  concurrency/                             19504  (140 files)
    frame_pool.rs                            196
    refusal.rs                               210
    result_drop.rs                           152
    resume_cells.rs                           34
    shard.rs                                  40
    synchronized.rs                           64
    blocker/                                 293  (5 files)
      call.rs                                131
      call_tests.rs                          218  [test]
      handoff.rs                              99
      mod.rs                                  63
      tests.rs                               595  [test]
    carrier/                                1828  (13 files)
      deference.rs                           279
      drain.rs                                93
      drive.rs                               167
      id.rs                                   23
      launch.rs                               91
      launch_tests.rs                        359  [test]
      load.rs                                171
      mod.rs                                 125
      registry.rs                            435
      serve.rs                                51
      spawn.rs                               165
      step.rs                                228
      tests.rs                               713  [test]
    channel/                                 411  (5 files)
      mod.rs                                  63
      recv.rs                                105
      send.rs                                105
      state.rs                               138
      tests.rs                               419  [test]
    coro/                                   4985  (31 files)
      consume.rs                             254
      create.rs                              213
      deadline_tests.rs                      212  [test]
      future_word.rs                          49
      holder.rs                               53
      idle_park.rs                           176
      io.rs                                  118
      io_abandon.rs                          334
      io_poller.rs                           362
      io_poller_contract_tests.rs            792
      join.rs                                340
      mod.rs                                  89
      primitive_wait.rs                       87
      primitive_wait_tests.rs                334  [test]
      round.rs                               177
      scheduler.rs                            40
      settlement.rs                          144
      task_wait_tests.rs                     247  [test]
      tests.rs                              1134  [test]
      types.rs                               277
      offload/                              1120  (6 files)
        gate.rs                               54
        job.rs                               115
        mod.rs                               121
        outcome.rs                           168
        pool.rs                              363
        pool_tests.rs                        299
      scheduler/                             360  (5 files)
        capture.rs                            86
        look_budget.rs                        50
        messages.rs                           24
        reactor_advance.rs                   179
        registration.rs                       21
    distribute/                              934  (4 files)
      loan.rs                                207
      settle.rs                              101
      injector/                              626  (2 files)
        mod.rs                               313
        route.rs                             313
    inbox/                                   678  (6 files)
      mailbox.rs                             322
      messages.rs                             75
      mod.rs                                  41
      notifier_wait.rs                        70
      park.rs                                113
      slot.rs                                 57
    stack/                                  3423  (22 files)
      block.rs                               400
      block_sys_unix.rs                       82
      block_sys_windows.rs                   103
      grow.rs                                295
      grow_sys_unix.rs                       421
      grow_sys_windows.rs                    153
      mod.rs                                  35
      pool.rs                                189
      switch/                               1745  (14 files)
        aarch64_aapcs64.rs                   190
        aarch64_win64.rs                     284
        activation_release.rs                 83
        activation_stack.rs                  308
        context.rs                           106
        mod.rs                               200
        teb.rs                                27
        x86_64_unix.rs                       182
        x86_64_win64.rs                      365
        tests/                              2272  (5 files)  [test]
          arm_aarch64_unix.rs                263
          arm_aarch64_windows.rs             342
          arm_x86_64_unix.rs                 185
          arm_x86_64_windows.rs              436
          mod.rs                            1046
    sync/                                   1328  (10 files)
      mod.rs                                  72
      platform/                              751  (4 files)
        thread_id.rs                          48
        unix.rs                              315
        unix_futex.rs                        127
        windows.rs                           261
      primitives/                            505  (5 files)
        condvar.rs                            71
        mutex.rs                             108
        oneshot.rs                           119
        publish_once.rs                       88
        rwlock.rs                            119
    synchronized/                            211  (3 files)
      entries.rs                             101
      registry.rs                            110
      tests.rs                               382  [test]
    task/                                   1950  (10 files)
      context_state.rs                        74
      fault.rs                               117
      handle_bind.rs                         136
      mod.rs                                  18
      side.rs                                251
      table.rs                               285
      table_abandon.rs                        92
      table_wake.rs                          152
      table_write.rs                         429
      tcb.rs                                 396
    thread/                                 1441  (13 files)
      finish.rs                              126
      give_up.rs                              31
      mod.rs                                  69
      os_pair.rs                             267
      os_sys_unix.rs                          90
      os_sys_windows.rs                      109
      os_thread.rs                           258
      spawn_args.rs                          204
      spawn_latch.rs                         105
      tasks.rs                               109
      tests.rs                               190  [test]
      thread_names.rs                         35
      wake.rs                                 38
    wait/                                   1326  (12 files)
      closed.rs                               47
      drive.rs                               286
      latch.rs                               129
      list.rs                                190
      lock.rs                                178
      mod.rs                                  66
      park_tests.rs                          345  [test]
      poll_form_tests.rs                     317  [test]
      rwlock.rs                              296
      semaphore.rs                           109
      sleep.rs                                25
      tests.rs                               813  [test]
  exception/                                1433  (10 files)
    context.rs                                38
    free.rs                                   98
    mod.rs                                    68
    native_throw.rs                          299
    panic.rs                                 185
    payload.rs                               340
    registry.rs                              146
    slot.rs                                  140
    stash.rs                                  82
    verbose.rs                                37
  ffi/                                      5957  (38 files)
    contract_tests.rs                        167
    ffi.rs                                    97
    os_env.rs                                284
    os_sleep.rs                              224
    os_time.rs                               316
    printf.rs                                373
    stdio_streams.rs                          83
    win32.rs                                  74
    fs_shims/                               2402  (16 files)
      abi.rs                                 193
      mod.rs                                 175
      path.rs                                158
      tree.rs                                145
      sys_unix/                              565  (3 files)
        mod.rs                               345
        open.rs                               97
        process_path.rs                      123
      sys_windows/                          1166  (9 files)
        descend.rs                           171
        ffi.rs                               192
        mod.rs                                50
        mutate.rs                             86
        open.rs                              117
        process_path.rs                       84
        query.rs                             124
        walk.rs                               84
        wide.rs                              258
    marshal/                                 978  (8 files)
      byte_at.rs                              60
      char_count.rs                           61
      exception.rs                           197
      mod.rs                                 367
      string_clone.rs                         60
      string_concat.rs                        64
      string_free.rs                         115
      string_len.rs                           54
    process_args/                            483  (4 files)
      abi.rs                                  75
      mod.rs                                  77
      sys_unix.rs                            158
      sys_windows.rs                         173
    process_env/                             476  (2 files)
      abi.rs                                 153
      mod.rs                                 323
  host/                                      864  (5 files)
    cache_query.rs                           292
    cpu_count.rs                             260
    largest_cache.rs                          39
    llc.rs                                   246
    mod.rs                                    27
  mem/                                      7394  (38 files)
    arena/                                  3796  (15 files)
      blob.rs                                 79
      bump.rs                                194
      chunk.rs                               123
      finalizers.rs                          140
      legacy.rs                              161
      mod.rs                                 299
      slot.rs                                307
      state.rs                               223
      tests/                                2270  (7 files)
        big.rs                               327
        bump.rs                              395
        chunks.rs                            330
        finalizers.rs                        368
        marks.rs                             416
        slots.rs                             261
        support.rs                           173
    heap/                                    752  (5 files)
      global_alloc.rs                        192
      huge_pages.rs                           65
      mapping_move.rs                         90
      memory.rs                              308
      mmap_registry.rs                        97
    recycle/                                 607  (4 files)
      block_cache.rs                         304
      freed_fill.rs                           29
      shared_cache.rs                        145
      string_cache.rs                        129
    shared/                                  540  (2 files)
      refcount.rs                            191
      shared_obj.rs                          349
    stats/                                  1699  (12 files)
      alloc_report.rs                        145
      alloc_stats.rs                         375
      alloc_track.rs                         410
      counted_strings.rs                      55
      live_blocks.rs                         134
      module_release.rs                       74
      module_release_count.rs                 42
      recorder_slot.rs                        80
      released_fill.rs                       101
      resize.rs                              184
      shared_block_trace.rs                   48
      shim_guard.rs                           51
  profile/                                  1028  (9 files)
    dump.rs                                  270
    entry.rs                                  42
    hooks.rs                                 151
    interrupt.rs                              97
    mod.rs                                    75
    registry.rs                              115
    stop_event.rs                             65
    stop_signal.rs                            55
    tree.rs                                  158
  simd_dispatch/                            1132  (7 files)
    cpu_features.rs                          287
    fma.rs                                   307
    fused_f32.rs                             152
    level_cap.rs                              38
    mod.rs                                    94
    operands_tests.rs                         76  [test]
    vmath.rs                                 254
  stress/                                    587  (5 files)  [test]
    arena_reentrance_tests.rs                166
    mutex_contention_tests.rs                147
    refcount_drop_race_tests.rs              119
    spawn_join_race_tests.rs                 133
    tests.rs                                  22
```

`axle_runtime/axle` — the semantics roots loaded before any `std/*`:

```
axle/
  console.axle                               126
  lang.axle                                   88
```

`axle_tls`:

```
src/
  error.rs                                    71
  handles.rs                                 102
  lib.rs                                     160
  stream.rs                                  170
```

`axle_reactor`:

```
src/
  ids.rs                                      40
  lib.rs                                     270
  platform.rs                                 96
  poller.rs                                   63
  queue.rs                                   400
  slot.rs                                     79
  waiters.rs                                 310
```
