# The runtime crates — module inventory

**What.** The file inventory of the three runtime crates that ship beside a
compiled program. **Why.** A file that grows in the runtime is a file in every
binary, so the sizes are kept visible. **How.** The full tree is generated and
gated by `axle_doccheck`, and the sections around it name each crate's role.

Every file of the three crates that ship beside a compiled program — the
runtime, the TLS stack, and the reactor — with its line count, so the size of
each is read rather than guessed. For `axle_runtime` that is its `src/` tree,
its `axle/` semantics roots and its `native/` shims; the two smaller crates
carry a `src/` tree each.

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
from it. [`contract_tests.rs`](../../../crates/0-base/axle_common/src/contract_tests.rs)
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
  diag.rs                                    184
  halt.rs                                     51
  hash.rs                                     89
  lazy_slot.rs                               109
  lib.rs                                     453
  stackfmt.rs                                115
  strength_reduce.rs                         129
  test_support.rs                             18
  thread_teardown.rs                         101
  concurrency/                             17472  (109 fichiers)
    frame_pool.rs                            187
    refusal.rs                               156
    resume_cells.rs                           26
    shard.rs                                  40
    synchronized.rs                          335
    blocker/                                 173  (3 fichiers)
      handoff.rs                             114
      mod.rs                                  59
      tests.rs                               595  [test]
    carrier/                                1660  (11 fichiers)
      deference.rs                           243
      drain.rs                                92
      drive.rs                               179
      id.rs                                   23
      load.rs                                174
      mod.rs                                 119
      registry.rs                            447
      serve.rs                                51
      spawn.rs                               141
      step.rs                                191
      tests.rs                               712  [test]
    channel/                                 371  (5 fichiers)
      mod.rs                                  62
      recv.rs                                 86
      send.rs                                 85
      state.rs                               138
      tests.rs                               419  [test]
    coro/                                   4217  (18 fichiers)
      consume.rs                             302
      create.rs                              138
      idle_park.rs                           174
      io.rs                                  110
      io_abandon.rs                          329
      io_poller.rs                           360
      io_poller_contract_tests.rs            792
      join.rs                                375
      mod.rs                                  71
      round.rs                               304
      scheduler.rs                           320
      task_wait_tests.rs                     245  [test]
      tests.rs                               901  [test]
      types.rs                               238
      offload/                               704  (4 fichiers)
        gate.rs                               54
        mod.rs                               119
        outcome.rs                           157
        pool.rs                              374
    distribute/                              871  (4 fichiers)
      loan.rs                                239
      settle.rs                              113
      injector/                              519  (2 fichiers)
        mod.rs                               230
        route.rs                             289
    inbox/                                   639  (4 fichiers)
      mailbox.rs                             414
      messages.rs                             83
      mod.rs                                  34
      park.rs                                108
    stack/                                  3179  (17 fichiers)
      block.rs                               408
      block_sys_unix.rs                       82
      block_sys_windows.rs                    90
      grow.rs                                298
      grow_sys_unix.rs                       420
      grow_sys_windows.rs                    150
      mod.rs                                  35
      pool.rs                                189
      switch/                               1507  (9 fichiers)
        aarch64_aapcs64.rs                   190
        aarch64_win64.rs                     284
        activation_stack.rs                  164
        context.rs                           106
        mod.rs                               195
        teb.rs                                19
        tests.rs                            2079  [test]
        x86_64_unix.rs                       182
        x86_64_win64.rs                      367
    sync/                                   1317  (10 fichiers)
      mod.rs                                  72
      platform/                              741  (4 fichiers)
        thread_id.rs                          48
        unix.rs                              309
        unix_futex.rs                        127
        windows.rs                           257
      primitives/                            504  (5 fichiers)
        condvar.rs                            71
        mutex.rs                             107
        oneshot.rs                           119
        publish_once.rs                       88
        rwlock.rs                            119
    task/                                   1797  (10 fichiers)
      context_state.rs                        74
      fault.rs                               117
      handle_bind.rs                         125
      mod.rs                                  18
      side.rs                                255
      table.rs                               222
      table_abandon.rs                        90
      table_wake.rs                          110
      table_write.rs                         397
      tcb.rs                                 389
    thread/                                 1338  (12 fichiers)
      finish.rs                              126
      mod.rs                                  65
      os_pair.rs                             234
      os_sys_unix.rs                          90
      os_sys_windows.rs                      109
      os_thread.rs                           252
      spawn_args.rs                          174
      spawn_latch.rs                         105
      tasks.rs                               109
      tests.rs                               116  [test]
      thread_names.rs                         36
      wake.rs                                 38
    wait/                                   1166  (10 fichiers)
      closed.rs                               28
      drive.rs                               225
      holder.rs                               29
      latch.rs                               111
      list.rs                                189
      lock.rs                                164
      mod.rs                                  53
      rwlock.rs                              268
      semaphore.rs                            99
      tests.rs                               696  [test]
  exception/                                1409  (10 fichiers)
    context.rs                                38
    free.rs                                   89
    mod.rs                                    68
    native_throw.rs                          316
    panic.rs                                 166
    payload.rs                               342
    registry.rs                              131
    slot.rs                                  140
    stash.rs                                  82
    verbose.rs                                37
  ffi/                                      5703  (35 fichiers)
    ffi.rs                                    97
    os_env.rs                                294
    os_sleep.rs                              224
    os_time.rs                               320
    printf.rs                                449
    win32.rs                                  59
    fs_shims/                               2354  (15 fichiers)
      abi.rs                                 341
      mod.rs                                 153
      path.rs                                158
      sys_unix/                              553  (3 fichiers)
        mod.rs                               345
        open.rs                               85
        process_path.rs                      123
      sys_windows/                          1149  (9 fichiers)
        descend.rs                           171
        ffi.rs                               191
        mod.rs                                50
        mutate.rs                             86
        open.rs                              101
        process_path.rs                       84
        query.rs                             124
        walk.rs                               84
        wide.rs                              258
    marshal/                                 943  (8 fichiers)
      byte_at.rs                              60
      char_count.rs                           61
      exception.rs                           179
      mod.rs                                 377
      string_clone.rs                         60
      string_concat.rs                        64
      string_free.rs                          88
      string_len.rs                           54
    process_args/                            481  (4 fichiers)
      abi.rs                                  73
      mod.rs                                  77
      sys_unix.rs                            158
      sys_windows.rs                         173
    process_env/                             482  (2 fichiers)
      abi.rs                                 151
      mod.rs                                 331
  host/                                      829  (4 fichiers)
    cache_query.rs                           301
    cpu_count.rs                             260
    llc.rs                                   243
    mod.rs                                    25
  mem/                                      3987  (18 fichiers)
    arena/                                  1461  (6 fichiers)
      bump.rs                                297
      chunk.rs                               126
      finalizers.rs                          140
      mod.rs                                 391
      slot.rs                                314
      state.rs                               193
    heap/                                    759  (5 fichiers)
      global_alloc.rs                        185
      huge_pages.rs                           61
      mapping_move.rs                         90
      memory.rs                              326
      mmap_registry.rs                        97
    recycle/                                 616  (3 fichiers)
      block_cache.rs                         347
      shared_cache.rs                        141
      string_cache.rs                        128
    shared/                                  543  (2 fichiers)
      refcount.rs                            205
      shared_obj.rs                          338
    stats/                                   608  (2 fichiers)
      alloc_stats.rs                         418
      alloc_track.rs                         190
  profile/                                   773  (3 fichiers)
    dump.rs                                  268
    interrupt.rs                             117
    mod.rs                                   388
  simd_dispatch/                             713  (4 fichiers)
    cpu_features.rs                          149
    fma.rs                                   220
    mod.rs                                    79
    reduce.rs                                265
  stress/                                    587  (5 fichiers)  [test]
    arena_reentrance_tests.rs                166
    mutex_contention_tests.rs                147
    refcount_drop_race_tests.rs              119
    spawn_join_race_tests.rs                 133
    tests.rs                                  22
```

`axle_runtime/axle` — the semantics roots loaded before any `std/*`:

```
axle/
  console.axle                               127
  lang.axle                                   88
```

`axle_runtime/native` — the Rust shims:

```
native/
  lang.rs                                     30
```

`axle_tls`:

```
src/
  error.rs                                    67
  handles.rs                                  78
  lib.rs                                     148
  stream.rs                                  140
```

`axle_reactor`:

```
src/
  lib.rs                                     262
  platform.rs                                 94
  poller.rs                                   63
  queue.rs                                   395
  slot.rs                                     79
  waiters.rs                                 295
```
