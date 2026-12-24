# The stdlib crates — module inventory

**What it is.** The module inventory of the stdlib crates. **Why it matters.** It shows which files hold Axle source, which hold the native shims, and how they pair. **How to use it.** Read the frontier section first, then the full tree.

Every file of the stdlib — its Rust half and the proc-macro crate that carries
the FFI attribute it shares with the runtime — with its line count, production
lines in Rust and raw lines in the `.axle` surface, so the size of the surface
and of its native edge is read rather than guessed.

[`README.md`](README.md) says what the stdlib exposes and how the `.axle`
surface and its `native/` half are kept in step; this page states the trees it
describes, counted: `src/`, the `.axle` surface under `axle/`, and the Rust
shims under `native/`. The `build.rs` and its `build_modules/` are the one
foyer left out, and are counted where their crate is built.

## The three trees

The generated blocks inventory the crate's three foyers, one block each:

- **`axle/`** — the `.axle` modules, the user-facing surface: 48 thematic
  modules plus 10 FFI-binding modules under `ffi/`. They are *inputs* that
  `build.rs` compiles into the embedded bitcode, not Rust modules. Their block
  counts raw lines: an Axle source carries no `#[cfg(test)]` region, so a whole
  file is production.
- **`native/`** — the Rust shims, mounted from `lib.rs` by
  `#[path = "../native/mod.rs"]`. Rust, a sibling of `src/`, and its block is
  counted in production lines exactly as a `src/` tree is.
- **`src/`** — the crate proper: the two embedded blobs (`STDLIB_BITCODE`,
  `STDLIB_METADATA`) and the source fingerprint.

So the page carries both the crate's shell and the surface it ships;
`build.rs` and `build_modules/` — the host-side compiler of that surface —
remain the one foyer outside every block.

## What is `.axle`, what stays Rust, and why

The line is narrow and deliberate: **a Rust native exists for what the language
cannot express, and for nothing else.** That is

- **mutable global state** — a level threshold, a cached table, an atomic
  counter; Axle has no writable global, so a module holding one keeps a native;
- **a callback crossing the FFI boundary** — an Axle closure reaching a Rust
  trampoline; no such ABI is wired, which is why a thread's entry is a named
  function lowered by the compiler (`Thread::run` / `Thread::create`) rather
  than a value handed to a native;
- **a Rust-side type the marshalling layer owns** — anything that must
  construct an `AxleString` or an `AxleException` from Rust rather than return a
  value.

Crossing the OS boundary is **not** the test. `@target(os = …)` puts the
platform split inside the language — a gated declaration is removed before any
name is registered, so it binds that platform's own syscall directly — and two
gated `extern "C"` declarations plus one Axle body express what would
otherwise be a pair of `#[cfg]` blocks. Everything above a syscall that is computation over
bytes — parsing, formatting, buffering, framing, argument assembly, error
mapping — is `.axle`. `crates/5-stdlib/axle_stdlib/axle/io/io.axle` is the
worked example: the stream classes, buffering and error paths over
the `fileOpen` seam (`axle_rt_file_open`) and the libc `fread` / `fwrite` bindings
in `ffi/libc/fs.axle`, with no native pair.

**And the choice is a link-time consequence, not taste.** A native compiles into
`axle_stdlib`'s **object**; an `.axle` module compiles into its **bitcode**. A
staticlib fuses its codegen units into one object, so one `std` symbol undefined
in that object pulls `std`'s whole unit — the panic hook, the DWARF backtrace
reader, the symbol demangler — into *every* compiled program, reached or not.
Moving a module to `.axle` does not route that edge somewhere better: the object
that carried it stops existing.

## The mechanism that keeps the two halves in step

`crates/5-stdlib/axle_stdlib/build.rs` walks `axle/`, lexes / parses / semas
each module, scans the matching `native/<group>/<stem>.rs` for `#[axle_native]`
exports, and **fails the build** when a `.axle` `extern "C" fn` has no
correspondingly-named Rust shim, or when the receiver + arity disagree — the
mismatch that links fine and then reads a receiver as its first user argument.
A green `cargo build -p axle_stdlib` is therefore coherence by construction, not
by review.

`#[axle_native]` (in `axle_stdlib_macros`) is deliberately dumb: it expands to
`#[no_mangle] pub extern "C"` and **mangles nothing**, so `build.rs`'s validator
is the only place the naming convention is enforced. The FFI mangling keys on
the trailing **stem** alone (`__axle_stdlib_<stem>_*`), so moving a module
between groups moves no symbol, while renaming its stem renames every one of
them and the shims must follow in lock-step or the linker looks for symbols
nobody emits.

The build also refuses a **handle class** that declares a fallible constructor
(`constructor(...) ! E`): a handle class's constructor is its native `_new`
shim, and the call graph trusts that edge to raise nothing, so the exception
would cross every `new C(...)` without a poll.

The build refuses this shape with a message that names the handle class
(`crates/5-stdlib/axle_stdlib/build.rs`).

## The staleness guard

Both blobs enter a driver at **link** time, so `cargo build -p axle_stdlib`
refreshes them without relinking the compiler already in `target/` — a binary
that keeps compiling against the stdlib as it was before an edit, with a
well-formed blob whose *facts* are old. `build_modules/fingerprint.rs` is
compiled into both `build.rs` and `axle_stdlib_drift`, so producer and consumer
share one **content**-addressed digest; a `git checkout` or a `touch` rewrites
mtimes without changing a byte and must not be read as a change. `axle_cli`
refuses to build against a diverged tree, and the LSP warns the editor, since a
server has no command to refuse. The consumer is a crate of its own because
re-hashing walks a directory and those names are `std` entry points — the
link edge described above. [`README.md`](README.md) carries the full
argument.

## What this crate does not hold

- **The `.axle` semantics.** Class synthesis, the exception cascade and the `!`
  error-set checking are sema's; the roots (`Object`, `Exception`, `Closeable`,
  `Console`) live in `axle_runtime/axle`, loaded *before* any `std/*`
  ([`../runtime/README.md`](../runtime/README.md)).
- **The prelude decision.** What is auto-imported is `axle/prelude.toml`, plus
  the bare print vocabulary that lives on the builtin
  (`bare_prelude_id_for` in `axle_hir_core::tables::builtins`), not here.
- **The public reference.** The docs site's reference pages are generated by
  `axle_doc`, which walks the same `axle/` tree; the surface is the SSOT and
  this crate embeds a compiled view of it.

## What is not held

The coherence check runs **one way**: it enforces that every `.axle`
`extern "C" fn` has a Rust export, but a `#[axle_native]` Rust function with no
matching `.axle` declaration is not rejected — the reverse direction is noisier
(compiler-internal fns like `__string_concat` share the namespace) and is not
wired. An orphan shim therefore compiles, is scanned, and is never noticed.
`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` counts the exports against a
floor, which catches a collapse but not an extra.

The floor is set in `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`, which
counts the `#[axle_native]` annotations with `syn`. A second test in the same
file checks the mangled names that `stdlib.bc` declares.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave a block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module; a block walked for `.axle`
counts raw lines, since the language has no `#[cfg(test)]`. `[test]` marks a
file its parent declares under `#[cfg(test)] mod …`, listed with its raw lines
so its size is visible without being counted. Files come first in name order,
then subdirectories. One block per directory, in the order the registry
declares them.

`axle_stdlib` — the crate shell:

```
src/
  lib.rs                                      81
```

`axle_stdlib/axle` — the `.axle` surface:

```
axle/
  collections/                              2091  (4 files)
    arraylist.axle                           727
    collections.axle                         150
    hashmap.axle                             754
    hashset.axle                             460
  concurrent/                                669  (1 files)
    concurrent.axle                          669
  core/                                     1116  (5 files)
    ascii.axle                               230
    bits.axle                                225
    bytes.axle                               415
    checks.axle                              131
    util.axle                                115
  ffi/                                      1025  (10 files)
    args.axle                                 40
    env.axle                                  93
    file.axle                                 50
    libm.axle                                329
    panic.axle                                15
    path.axle                                125
    libc/                                    373  (4 files)
      cstr.axle                               86
      fs.axle                                162
      mem.axle                               100
      proc.axle                               25
  io/                                       1983  (2 files)
    io.axle                                 1389
    path.axle                                594
  lang/                                      126  (1 files)
    lang.axle                                126
  net/                                      3264  (11 files)
    dns.axle                                 344
    http.axle                                232
    httpbody.axle                            299
    httpbytes.axle                           345
    httpcall.axle                            470
    httphead.axle                            271
    httpline.axle                            117
    httpreq.axle                             254
    httpxchg.axle                            231
    net.axle                                 637
    tls.axle                                  64
  numeric/                                   890  (3 files)
    ieee.axle                                134
    math.axle                                649
    random.axle                              107
  sys/                                      1271  (6 files)
    cli.axle                                 154
    env.axle                                 206
    process.axle                             430
    sys.axle                                 219
    sysinfo.axle                             219
    target.axle                               43
  system/                                    117  (1 files)
    log.axle                                 117
  text/                                     5687  (12 files)
    boxing.axle                              692
    checksum.axle                             99
    csv.axle                                 247
    encoding.axle                            362
    escape.axle                              415
    hashing.axle                             305
    json.axle                                904
    regex.axle                               169
    text.axle                               1453
    url.axle                                 460
    uuid.axle                                 93
    version.axle                             488
  time/                                      679  (2 files)
    datetime.axle                            534
    time.axle                                145
```

`axle_stdlib/native` — the Rust shims:

```
native/
  caller_buffer.rs                            52
  class_names.rs                              25
  diagnostics.rs                              15
  errors.rs                                   37
  handles.rs                                 257
  mod.rs                                      40
  concurrent/                               1383  (7 files)
    atomics.rs                               431
    channels.rs                              375
    latch.rs                                 125
    locks.rs                                 238
    mod.rs                                    16
    thread.rs                                 48
    waiting.rs                               150
  io/                                        239  (2 files)
    io.rs                                    236
    mod.rs                                     3
  net/                                      5757  (29 files)
    addr.rs                                  173
    blocking.rs                               80
    connect.rs                               284
    dns.rs                                   129
    inet.rs                                  157
    loopback.rs                               77  [test]
    mod.rs                                    54
    refusal.rs                               169
    server_socket.rs                         330
    socket.rs                                341
    socket_wait.rs                           250
    socket_wait_tests.rs                     258
    stream.rs                                386
    stream_wait.rs                           301
    stream_wait_tests.rs                     212
    timeout.rs                                90
    sys/                                    2543  (13 files)
      blocking_wait.rs                       165
      mod.rs                                 311
      sock.rs                                312
      sock_shared.rs                         140
      sys_unix/                              684  (4 files)
        error.rs                              68
        mod.rs                               376
        resolve.rs                           142
        sockaddr.rs                           98
      sys_windows/                           931  (5 files)
        error.rs                              77
        ffi.rs                               210
        mod.rs                               396
        resolve.rs                           144
        sockaddr.rs                          104
  numeric/                                   234  (3 files)
    math.rs                                   22
    mod.rs                                     4
    random.rs                                208
  sys/                                      2618  (12 files)
    mod.rs                                    17
    process.rs                                67
    subprocess.rs                            395
    sys.rs                                   250
    subprocess/                             1889  (8 files)
      spawn.rs                               217
      spawn/                                1672  (7 files)
        sys_unix.rs                          405
        sys_windows.rs                       412
        sys_unix/                            294  (2 files)
          actions.rs                         175
          marshal.rs                         119
        sys_windows/                         561  (3 files)
          encode.rs                          231
          ffi.rs                             193
          handles.rs                         137
  system/                                    129  (2 files)
    log.rs                                   123
    mod.rs                                     6
  text/                                      898  (5 files)
    json.rs                                   19
    mod.rs                                     6
    regex.rs                                 354
    text.rs                                  415
    uuid.rs                                  104
```

`axle_stdlib_macros`:

```
src/
  error.rs                                    18
  export_attribute.rs                         29
  lib.rs                                      68
  refusal.rs                                  41
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Reverse coherence: a `#[axle_native]` Rust function with no `.axle` declaration | Not rejected. The reverse direction is noisy because compiler-internal functions such as `__string_concat` share the namespace. | The cross-check in `build_modules/native_scan.rs`, filtered by the internal-name list. |
