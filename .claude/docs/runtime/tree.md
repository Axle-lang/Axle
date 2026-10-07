# The runtime crates — module inventory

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

The crate's production code names none of `std::{env, fs, io, net, process,
thread, time}`. Each is an entry point whose body reaches `panic!`, and the
staticlib fuses to one object, so a single undefined symbol here loads `std`'s
unit into every compiled program — a `fn main() { return 0; }` paying for a
clock it never reads. Each has a seam instead: `ffi/os_time.rs`, `ffi/os_env.rs`,
`ffi/process_env/`, `ffi/process_args/`, `ffi/fs_shims/`,
`concurrency/thread/os_thread.rs`, `concurrency/sync/sys_*.rs`, `diag.rs`, `halt.rs`.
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
  makes no such call: the arena's chunks and `Shared<T>`'s blocks stay uncounted.
- **The huge tier is Linux-only.** Every other platform, and every
  under-pressure fallback, returns a libc pointer — which is why the huge free
  discriminates on the pointer's alignment rather than on the size it was handed.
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
  diag.rs                                    147
  halt.rs                                     51
  hash.rs                                     89
  lazy_slot.rs                               109
  lib.rs                                     288
  stackfmt.rs                                115
  strength_reduce.rs                         129
  thread_teardown.rs                          72
  concurrency/                              5892  (29 fichiers)
    frame_pool.rs                            223
    synchronized.rs                          369
    task_table.rs                            293
    coro/                                   2344  (12 fichiers)
      consume.rs                             315
      io.rs                                  102
      io_poller.rs                           206
      join.rs                                276
      mod.rs                                 189
      round.rs                               202
      scheduler.rs                           269
      types.rs                               230
      offload/                               555  (4 fichiers)
        gate.rs                               90
        mod.rs                               104
        outcome.rs                           140
        pool.rs                              221
    sync/                                   1652  (10 fichiers)
      channel.rs                             336
      condvar.rs                              71
      mod.rs                                  66
      mutex.rs                               107
      reentrant.rs                           137
      rwlock.rs                              119
      sys_unix.rs                            357
      sys_unix_futex.rs                      133
      sys_windows.rs                         274
      thread_id.rs                            52
    thread/                                 1011  (4 fichiers)
      mod.rs                                 325
      os_thread.rs                           413
      spawn_args.rs                          148
      spawn_latch.rs                         125
  exception/                                1175  (8 fichiers)
    free.rs                                   69
    mod.rs                                    55
    native_throw.rs                          266
    panic.rs                                 166
    payload.rs                               294
    registry.rs                              131
    slot.rs                                  130
    verbose.rs                                64
  ffi/                                      5400  (33 fichiers)
    ffi.rs                                    80
    os_env.rs                                248
    os_time.rs                               391
    printf.rs                                427
    fs_shims/                               2351  (15 fichiers)
      abi.rs                                 341
      mod.rs                                 153
      path.rs                                158
      sys_unix/                              553  (3 fichiers)
        mod.rs                               345
        open.rs                               85
        process_path.rs                      123
      sys_windows/                          1146  (9 fichiers)
        descend.rs                           171
        ffi.rs                               188
        mod.rs                                50
        mutate.rs                             86
        open.rs                              101
        process_path.rs                       84
        query.rs                             124
        walk.rs                               84
        wide.rs                              258
    marshal/                                 940  (8 fichiers)
      byte_at.rs                              60
      char_count.rs                           61
      exception.rs                           179
      mod.rs                                 374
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
  host/                                      560  (3 fichiers)
    cache_query.rs                           301
    llc.rs                                   235
    mod.rs                                    24
  mem/                                      3304  (14 fichiers)
    arena/                                  1081  (5 fichiers)
      bump.rs                                297
      chunk.rs                               126
      finalizers.rs                          120
      mod.rs                                 370
      state.rs                               168
    heap/                                    520  (2 fichiers)
      global_alloc.rs                        185
      memory.rs                              335
    recycle/                                 613  (3 fichiers)
      block_cache.rs                         344
      shared_cache.rs                        141
      string_cache.rs                        128
    shared/                                  543  (2 fichiers)
      refcount.rs                            205
      shared_obj.rs                          338
    stats/                                   547  (2 fichiers)
      alloc_stats.rs                         360
      alloc_track.rs                         187
  profile/                                   712  (2 fichiers)
    dump.rs                                  274
    mod.rs                                   438
  simd_dispatch/                             697  (4 fichiers)
    cpu_features.rs                          149
    fma.rs                                   204
    mod.rs                                    79
    reduce.rs                                265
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
  lib.rs                                     153
  platform.rs                                 88
  queue.rs                                   227
  slot.rs                                     79
```
