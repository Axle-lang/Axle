# stdlib — `std/*` modules

**What.** The index of the `std/*` modules, one page per group.
**Why.** A module's group says where its name is documented and whether it needs a
Rust native.
**How to read it.** Find your question below, then open the page.

58 `.axle` modules sit under `crates/5-stdlib/axle_stdlib/axle/` (48 thematic and
10 FFI-binding modules under `ffi/`). Rust shims under
`crates/5-stdlib/axle_stdlib/native/` back the modules that need one, which is a
narrower set than "the ones that touch the OS"
([when a module needs a Rust native](#when-a-module-needs-a-rust-native-at-all)).
A module with no native pair compiles to bitcode like user code.

## Start from the question

| Question | Page or section |
|---|---|
| Method, class or free function? Is a name in the prelude? | [`surface-convention.md`](surface-convention.md), [Prelude](#prelude--auto-imported-names) |
| `ArrayList`, `HashMap`, `HashSet` | [`collections.md`](collections.md) |
| Files, readers, writers, `Scanner`, paths | [`io.md`](io.md) |
| Strings, regex, JSON, CSV, encodings, UUID, URL | [`text.md`](text.md) |
| Math, random, IEEE-754 | [`numeric.md`](numeric.md) |
| Time and dates | [`time.md`](time.md) |
| Process, CLI, environment, logging | [`sys.md`](sys.md) |
| Tasks, locks, channels, atomics | [`concurrent.md`](concurrent.md) |
| TCP, HTTP, TLS, DNS | [`net.md`](net.md) |
| `ascii`, `bits`, `bytes`, checks, `Pair` / `Optional` | [`core.md`](core.md) |
| The exception hierarchy | [`lang.md`](lang.md) |
| Does my module need a Rust native? | [below](#when-a-module-needs-a-rust-native-at-all) |
| Why is my edit not picked up? | [The staleness guard](#the-staleness-guard) |

## Module paths

Paths mirror the on-disk layout: `axle/text/regex.axle` is `std/text/regex`,
written `use std::text::regex`. When a group's own file shares the group name
(`axle/io/io.axle`), the path collapses to the umbrella (`std/io`).

Module paths mirror the on-disk layout: `axle/text/regex.axle` → `std/text/regex`, reachable from user code via `use std::text::regex`. When a group's own `.axle` file shares the group name (`axle/io/io.axle`), the path collapses to the umbrella (`std/io`).

## Layout at a glance

```text
crates/5-stdlib/axle_stdlib/
├── axle/                 .axle surface, compiled to bitcode (every module)
│   ├── prelude.toml      auto-imported names (single source of truth)
│   ├── ffi/              raw foreign bindings, bound once
│   └── <group>/<stem>.axle
├── native/<group>/<stem>.rs   Rust natives, only where the language cannot express it
├── build.rs              compiles axle/ -> STDLIB_BITCODE, STDLIB_METADATA
└── build_modules/        metadata, fingerprint, wait-export derivations
```

```text
use std::text::regex ──► compiler resolves through the metadata blob
                              │
                              ├──► the module's bitcode
                              └──► __axle_stdlib_<stem>_* (its native pair)
```

## When a module needs a Rust native at all

**Crossing the OS boundary is not the answer.** The line does not fall at "the
OS-boundary modules", because `@target(os = …)` puts the platform split inside
the language.

- A `.axle` declaration gated on a target is *removed before any name is
  registered*. It is never typechecked against the other target's world, so it may
  bind that platform's own syscall directly
  ([`../overview/ports.md`](../overview/ports.md)).
- Two gated `extern "C"` declarations and one Axle body above them express what
  would otherwise be a pair of `#[cfg]` blocks.

So the rule is the narrower one: **a Rust native exists for what the language
cannot express**, and for nothing else:

- **mutable global state** — a level threshold, a cached table, an atomic
  counter. Axle has no writable global, so a module holding one keeps a native.
- **a callback crossing the FFI boundary** — an Axle closure reaching a Rust
  trampoline. No stdlib class needs one: a language-level `spawn fn()` reaches
  the runtime through codegen, not through a stdlib native.
- **a Rust-side type the marshalling layer owns** — anything that must construct
  an `AxleString` or an `AxleException` from Rust rather than return a value.

Everything else — parsing, formatting, buffering, framing, argument assembly,
error mapping — is computation over bytes and belongs in `.axle`, whether or not
it sits above a syscall. `axle/io/io.axle` is the worked example: the whole
stream-class surface, its buffering and its error paths over the `fileOpen` seam
(`axle_rt_file_open`) and the libc `fread` / `fwrite` bindings, with no native pair.

**The choice has a link-time consequence, so it is not taste.** A native compiles into `axle_stdlib`'s
**object**; an `.axle` module compiles into its **bitcode**.

```text
staticlib ── codegen units fused into one object
                   │ one `std` symbol undefined in it
                   ▼
   linker pulls std's whole codegen unit (panic hook, DWARF backtrace
   reader, symbol demangler) into EVERY compiled Axle program,
   whether or not the code is ever reached
```

Moving a module to `.axle` does not reroute that edge: the object that carried it stops existing.

### Symbol names follow the file stem

Native pairs live at `crates/5-stdlib/axle_stdlib/native/<group>/<stem>.rs`. The
FFI mangling keys on the trailing path segment alone: symbols are
`__axle_stdlib_<stem>_*`.

| Change | Effect on symbols |
|---|---|
| move a module between groups | none |
| rename its **stem** | every symbol is renamed; the native shims must follow, or the linker looks for symbols nobody emits |

## Short module paths

A nested module also answers to a flat short spelling: `use std::math;` reaches
`std/numeric/math`.

**The resolution is a rule, not a table of pairs.**
`StdlibMetadata::canonical_module_path` answers a written path that names no
module by the one module whose *last segment* matches it under the same root. A
rule has no gap for a new module to fall into, while a written table ships every
new module with no short spelling until someone adds a line, and nothing says one
is missing.

The rule answers the input unchanged in three cases, each of which fails as
the unresolved name it is (E0014) rather than resolving to a guess:

- the written path already names a module;
- nothing matches;
- **more than one** module shares the stem: an ambiguous short spelling resolves
  to nothing rather than to whichever came first.

A candidate *below* the written path is not a match either: `a/b` and a module
`a/b/b` share the stem `b`, and answering the child would turn a namespace into
one of its own members. The stdlib build collapses that shape first
(`axle/lang/lang.axle` is the module `std/lang`), so the case is a guard rather
than a bug.

Mangling is unaffected throughout — it keys on the stem. Locked by
`tests/samples/compile_pass/stdlib/short_module_aliases.axle`.

## FFI layering

Raw foreign bindings live **once**, in dedicated binding modules under
`axle/ffi/`; every consumer goes through `use std::ffi::…`:

- `ffi/libc/{mem,fs,cstr,proc}.axle` — libc bindings (`malloc` / `free` /
  `memcpy`, file I/O, C-string helpers, process control).
- `ffi/libm.axle` — libm transcendentals (`sqrt`, `cbrt`, `tanh`, …);
  a sibling of `libc` (separate library), bindings unprefixed (the
  `libm::` namespace qualifies).
- `ffi/{panic,path,file,env,args}.axle`: `axle_rt_*` runtime shims, one module per
  theme (panic reporter, path metadata / cwd / exe-path, file open, environment,
  command line; see [`../runtime/README.md`](../runtime/README.md)).

Two checks hold the layering:

| Check | Holds |
|---|---|
| `axle_internal_lint` `single-libc-binding` | one `@link(symbol = …)` binding per libc/libm symbol, under `ffi/` |
| `check_facade_delegates.sh` | a static façade class (`Random`, `Float`, `Char`) never re-declares an `extern "C" fn` its module exposes as a free fn; it delegates, so one FFI symbol keeps one Axle-side contract |

## The surface convention

Every stdlib surface answers one question — *who is the subject?* — asked as
three in order: an operation about **one value** is a method on it, one with
**state between two calls** is a class with a constructor, and one that is
neither is a **free function of a module**. A class with no field is none of
the three and is not written.

The rule, its prelude gate, and the cases that argue (`Random`,
`Float` / `Char`, `ProcessBuilder` / `Process`) are stated once in
[`surface-convention.md`](surface-convention.md).

## Conventions

- `new Foo()` direct — no `xxxNew` factory.
- A class earns its place by holding state ([`surface-convention.md`](surface-convention.md)).
- An OS-boundary class holds it as a single `handle : i64` field, which
  `axle_internal_lint` `vestigial-handle` requires a constructor or method to
  populate. The root `Object` in `runtime/lang`, a layout marker, is the only
  `i32` case.
- An explicit constructor (`Foo(...)`) is required **only** when the ctor takes
  parameters; sema synthesises an implicit zero-arg ctor otherwise, and `new Foo()`
  routes to the native `_new`.
- Exception classes carry zero fields.
- Throwing ABI: `(args..., err : *mut AxleException) -> T` with direct return. `err` is kept for binary compat but ignored — exceptions flow through `AxleException::raise`.
- Naming: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on sets/maps; `from(s)` for string factories (`of` is reserved).

## Sema-level enforcement

| Rule | Detail |
|---|---|
| `throw X(...)` needs `X` to descend from `Exception` | E0001 with a hint; bare classes are rejected |
| Every thrown or propagated exception needs a `!` set or a `catch` | E0005, the `RuntimeException` family included, in stdlib sources as in programs |
| Exception types need no `use` | `resolve_type` lazy-synthesises a stdlib class named (`Named { name }`) in a `!` set, `catch` or `:` supertype clause |
| A native that may park its caller is `@wait(parks)` | a word only a stdlib module may write, refused (E0011) in a program |

**`@wait(parks)` travels.** The build carries the fact to every consumer on
`HirFunctionExport::wait`, for a wrapper that reaches such a native too.

**A method returning its own receiver is an Axle body** (a fluent setter, the
`ProcessBuilder` chain, `StringBuilder.append`):

- it ends in `return self`, never a native returning the receiver;
- the build solves the body (`HirFunction::result_alias`) and exports the position
  on `HirFunctionExport::returned_argument`;
- a consumer that gets the method bodiless reads its result as a second name for
  the receiver, not a fresh value it releases twice;
- a native's Rust body is unread, so a native result is fresh. A handle class edits
  itself through a `void` native the body calls (`ProcessBuilder.__addArg`).

**A native may not arm an undeclared exception class.** If its body can arm a class
its `.axle` declaration does not name, the build fails (the `native_raise` module
of `build.rs`), because a `catch` on the declared class would not take it.

- The class set is resolved over the whole native crate, so a raise reached through
  a sibling helper counts.
- A raise whose class the scan cannot read is refused rather than assumed absent.
- A shim that arms nothing needs no `!`.

## Modules

| Doc | Covers |
|---|---|
| [`surface-convention.md`](surface-convention.md) | Where a name goes: method, class, or module free function — and what earns the bare prelude |
| [`lang.md`](lang.md) | Exception subclass cascade (roots in [`../runtime/lang.md`](../runtime/lang.md)) |
| [`core.md`](core.md) | `std/core/ascii`, `std/core/bits`, `std/core/bytes`, `std/core/checks`, `std/core/util` (`Pair` / `Optional` / `OptionalCell`) |
| [`io.md`](io.md) | `std/io` (File / BufferedReader / BufferedWriter / PrintWriter / Scanner / 4 streams) + `std/io/path` |
| [`text.md`](text.md) | `std/text` + `boxing` + `regex` + `csv` + `json` + `encoding` + `escape` + `uuid` + `url` + `version` + `hashing` + `checksum` |
| [`numeric.md`](numeric.md) | `std/numeric/math` + `std/numeric/random` + `std/numeric/ieee` (the IEEE-754 encoding primitives both widths share) |
| [`time.md`](time.md) | `std/time` + `std/time/datetime` (`LocalDateTime`) |
| [`sys.md`](sys.md) | `std/sys` + `process` + `cli` + `env` + `sysinfo` + `target`, and `std/system/log` |
| [`concurrent.md`](concurrent.md) | The two built-in concurrency worlds / locks / channels / atomics / latches / semaphores |
| [`net.md`](net.md) | `std/net` (TCP + HTTP + TLS + InetAddress) + `std/net/dns` |
| [`collections.md`](collections.md) | Monomorphised `ArrayList<T>` / `HashSet<T>` / `HashMap<K, V>` |

## Prelude — auto-imported names

`axle/prelude.toml` is the single source of truth. **The prelude is the language
vocabulary, not the library**: a name earns a place when it is unambiguous in
every program *and* called often enough for the qualifier to be a real cost
([the prelude gate](surface-convention.md#the-prelude-gate)).

Collections, I/O streams, net, concurrent primitives, regex, time, the boxing
facades and `Pair` / `Optional` / `Path` are library: they need an explicit
`use std::<module>::<Name>;`.

Four sections, plus one vocabulary that is not in the file at all:

**The bare print vocabulary** (`print`, `println`, `eprint`, `eprintln`) is
declared on the builtin, not in `prelude.toml`: `BuiltinSpec::bare_prelude` in
`axle_hir_core::tables::builtins`, read by `resolve_callable`.

Every other builtin
(`abs`, `hash_key`, `compare`, …) is reachable only through a builtin class's
method dispatch, never as a free-standing call: those are common-word names that
would collide with user identifiers
([`../runtime/console.md`](../runtime/console.md)).

| Section | What it makes bare |
|---|---|
| `[free_functions]` | `exit`, `sleep`, `now`, `nanoTime` (`std/sys`); `argc`, `hasEnv`, `pid`, `parentPid` (`std/sys/process`) |
| `[types]` | `Console` (`runtime/console`), `String` (`std/text`), the exception hierarchy (`Object`, `Exception` from `runtime/lang`, the rest from `std/lang`) |
| `[builtin_classes]` | the auto-synthesised classes below |
| `[internal]` | compiler-lowered `__` functions: `__string_concat` (`std/text`), `__array_index_get` / `__array_index_set` (`std/collections`) |

What stays out, and why:

- Only primitive-typed natives are auto-imported as free functions. The
  string-returning helpers (`osName` / `osArch` / `*Separator`, `cwd`, `getEnv`, …)
  stay behind a `use` until the `AxleString` return ABI is unified with Axle's
  `string == i8*` representation.
- The math, random, time and text free functions are not auto-imported: `pow`,
  `round`, `floor`, `seed`, `sin` are names a program is entitled to define
  (`tests/samples/problems/arithmetic/integer_pow.axle` redefines `pow`). Reach
  them through the receiver (`x.pow(e)`) or the module path
  (`use std::numeric::math;` then `math::pi()`).
- `Pair` / `Optional` / `Array` / `ArrayList` / `HashMap` / `HashSet` / `Path` are
  library types. `Future` is the built-in handle wrapper (`spawn` mints
  `Future<T>`) and needs no `use`.
- The `spawn` / `await` lowering is built into sema, not a prelude entry.

### `[builtin_classes]`

`Class.method(args)` routes to a `__`-prefixed dispatch id when one exists, and to
the regular handle FFI when it does not. Each entry earns its place under the
surface convention:
- `[builtin_classes]` — auto-synthesised, with `Class.method(args)` routed to
  a `__`-prefixed dispatch id when one exists and to the regular handle FFI
  when it does not. Six entries, each earning its place under the surface
  convention:

  | Entry | Module | Why a class |
  |---|---|---|
  | `Random` | | carries a stream |
  | `ProcessBuilder` | | carries a pid and live stdio handles |
  | `Process` | | carries a pid and live stdio handles |
  | `Float` | `std/text/boxing` | holds only what has no receiver: the producers `Float::parse` and the `f32` special constants |
  | `Char` | `std/text/boxing` | holds only what has no receiver: the producers `Char::fromI32` / `parse` and the `char` bounds |
  | `Console` | `runtime/console` | the one entry the convention does not justify; it stays for the reason in [`../runtime/console.md`](../runtime/console.md) |

  - Every value operation of an `f32` or a `char` is a method on the value
  (`x.sqrt()`, `c.toI32()`): the primitive-receiver gate admits both.
- A fieldless namespace class (`Math`, `System`, `I32`, `I64`, `F64`, `Bool`) has
  no entry and no file: each such member is a method on the value it is about, or a
  free function of its module.

## How metadata + bitcode are linked in

```text
axle/**.axle ──► axle_stdlib/build.rs (in-tree compiler)
                    ├──► STDLIB_BITCODE   (embedded bitcode)
                    └──► STDLIB_METADATA  (bincode, per-class metadata)
                              │
axle_cli::pipeline ───────────┤ decode_checked (+ RUNTIME_METADATA), once per process
                              ▼
                AnalyzeOptions::with_stdlib (merged class table)
                              │
axle_codegen::Compiler::link_with_stdlib ──► user bitcode + STDLIB_BITCODE ──► lld
```

`axle_stdlib/build.rs` compiles every `axle/**.axle` module with the in-tree
compiler and surfaces both blobs as `pub const` byte slices.

### The blobs are compiled for the crate's target

**Not for the machine running the build script.** A build script runs on the host,
and the release's Windows compiler is cross-built on Linux, so the host is the
wrong answer.

1. `TargetFacts::of_cargo_build_env()` (`axle_common::target`) reads cargo's
   `CARGO_CFG_TARGET_OS` / `CARGO_CFG_TARGET_ARCH` through
   `Platform::from_rust_target_os` / `Arch::from_rust_target_arch`, the mapping
   behind `Platform::host()`.
2. The build script hands it to sema (`AnalyzeOptions::target`, which decides every
   `@target(…)` arm) and to `Compiler::with_target` (triple and data layout).
3. An unset variable, or an OS or architecture with no port, is a typed
   `CargoTargetError` that fails the build, never a fallback to the host.

`axle_runtime/build.rs` calls the same function for `runtime.bc`, so the two blobs
cannot disagree. A blob compiled for the build host would carry its triple into
every fold (LLVM's "Linking two modules of different target triples" warning) and
its `@target` selection into every program. `check_platform_cross.sh` reads the
triple back out of each blob it cross-builds.

### Loading and versioning

`StdlibMetadata::decode_checked` verifies each blob's `schema_version` against
`CURRENT_SCHEMA_VERSION`. A stale or corrupt embedded blob is a typed
`MetaDecodeError`, surfaced as "binary is corrupt, reinstall" rather than a raw
bincode panic. `axle_cli::pipeline` holds the result behind a `OnceLock`.

The blob is bincode, positional and not self-describing, so a shape change is read
*wrong* rather than short. One entry per bump of `CURRENT_SCHEMA_VERSION`, naming
what moved and what the mis-decode would cost, lives in
[`METADATA_VERSIONS.md`](/crates/0-base/axle_hir_exports/METADATA_VERSIONS.md).
Read it before bumping, and add an entry when you do.

### The public reference

The public reference the site under `web/` renders is generated by the `axle_doc`
binary, one JSON per module plus `index.json`, into
web/apps/docs/src/content/reference/ through `pnpm gen` (`gen:reference`).

- That directory is gitignored build output, so it is named here in prose, not as a
  repository path: on a clean checkout it does not exist.
- `axle_doc` walks the same `crates/5-stdlib/axle_stdlib/axle/` tree and extracts
  doc comments via `axle_lexer`.
- The markdown under `docs/public/stdlib/reference/` is gitignored output and is
  not what the site reads.

### The staleness guard

**Both blobs enter a driver at link time**, so `cargo build -p axle_stdlib`
refreshes them without relinking the `axle.exe` already in `target/`. That binary
keeps compiling against the old stdlib.

`decode_checked` cannot see this: the schema is unchanged and the blob is
well-formed, only the *facts* are old. A method whose `!` throws list grew is
compiled as if it threw nothing, so sema raises no E0005, codegen emits no
post-call poll, and the exception is silently swallowed.

`build_modules/fingerprint.rs` closes that window. It is compiled into **both**
`build.rs` and `axle_stdlib_drift`, so producer and consumer share one digest
algorithm.

```text
build.rs ── hash SOURCE_ROOTS (axle/, native/, build.rs, build_modules/)
         └─► STDLIB_SOURCE_FINGERPRINT + STDLIB_SOURCE_DIR (stamped with the blobs)

driver   ── axle_stdlib_drift::source_drift() re-hashes that tree at run time
```

The stamp resolves when `src/lib.rs` compiles, the moment the blobs are
`include_bytes!`'d, so digest and blobs are one snapshot.

| Driver | On drift |
|---|---|
| `axle` (`build`, `run`, `check`, `bench`, `profile`, `ports`, compiling `toolchain` commands) | `axle_cli::stdlib_guard::ensure_fresh_stdlib` refuses at startup (`new` and `fmt` never load metadata) |
| `axle-mcp` | reports it from its health tools |
| `axle-lsp` | shows it once at `initialized` (`stdlib::stale_stdlib_warning`): there is no command to refuse, but hover and diagnostics would answer from old contracts |

**The consumer is its own crate, and that is the point.** `axle_stdlib` is
`crate-type = ["staticlib", "rlib"]`, and the staticlib is linked into every
compiled program.

- Re-hashing walks a directory (`read_dir`, `metadata`, `Path::join`), which name
  `std` entry points. An archive's object is taken all or nothing, so one of them
  in `axle_stdlib`'s own object drags `std`'s unit, the panic hook and the DWARF
  backtrace reader into a `fn main() { return 0; }`.
- A cargo feature would not close it: features unify across a build graph, so any
  command that also built `axle_cli` would switch the walk back on for the archive,
  with nothing going red.

`axle_stdlib` keeps the two `env!` strings, which carry no code.

Properties of the digest:

- **Content-addressed, never mtime-addressed.** A `git checkout` or a `touch`
  rewrites mtimes without changing a byte, and an mtime comparison would reject a
  correct binary.
- Every failure to read the tree degrades to `SourceDrift::Unavailable` (the
  installed-compiler case), so the guard reports staleness but never invents it.
- It runs before every build of a checkout, so files are read on a few threads and
  folded in sorted order, eight bytes per FNV step: the digest depends on the bytes
  alone.
- `fingerprint::SOURCE_ROOTS` is also what `build.rs` feeds to `cargo:rerun-if-changed=`, so
  the rebuild trigger and the watch set are one declaration.

## See also

- [`../runtime/`](../runtime/) — pre-loaded modules (`Object`, `Exception`, `Closeable`, `Console`)
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — sema integration
- `crates/5-stdlib/axle_stdlib/README.md` — crate-side overview
- `crates/7-dev/axle_doc/README.md` — public reference generator

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| String-returning free functions (`osName`, `osArch`, `*Separator`, `cwd`, `getEnv`, …) are not auto-imported | Deferred until the `AxleString` return ABI matches Axle's `string == i8*` representation | `[free_functions]` in `crates/5-stdlib/axle_stdlib/axle/prelude.toml` |
| `Console` stays a `[builtin_classes]` entry | Kept by exception: the surface convention does not justify a stateless class | Retired once the bare `print` family is the only path, see [`../runtime/console.md`](../runtime/console.md) |
