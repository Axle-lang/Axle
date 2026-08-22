# stdlib — `std/*` modules

42 `.axle` modules under `crates/5-stdlib/axle_stdlib/axle/` (37 thematic + 5 FFI-binding modules under `ffi/`), backed by Rust shims under `crates/5-stdlib/axle_stdlib/native/` (~304 `#[axle_native]` exports across 29 native source files) for the OS-boundary modules. Pure-algorithm modules (`core/*`, `text/{checksum,version,escape,hashing}`, `io/path`, …) have no native pair — they compile to bitcode like user code.

Module paths mirror the on-disk layout: `axle/text/regex.axle` → `std/text/regex`, reachable from user code via `use std::text::regex`. When a group's own `.axle` file shares the group name (`axle/io/io.axle`), the path collapses to the umbrella (`std/io`).

Native pairs at `crates/5-stdlib/axle_stdlib/native/<group>/<stem>.rs`. The FFI mangling keys on the trailing path segment alone, so the symbol shape (`__axle_stdlib_<stem>_*`) is unchanged from the pre-hierarchy build.

## Short module-path aliases

Nested module paths also answer to a flat short spelling
(`MODULE_PATH_ALIASES` in `crates/0-base/axle_hir/src/stdlib_metadata/mod.rs`,
resolved during sema's use-path classification; mangling is unaffected —
it keys on the stem). Locked by
`tests/samples/compile_pass/stdlib/short_module_aliases.axle`:

| Alias | Canonical |
|---|---|
| `std::math` | `std/numeric/math` |
| `std::random` | `std/numeric/random` |
| `std::process` | `std/system/process` |
| `std::env` | `std/system/env` |
| `std::sysinfo` | `std/system/sysinfo` |
| `std::cli` | `std/system/cli` |
| `std::log` | `std/system/log` |
| `std::regex` | `std/text/regex` |
| `std::boxing` | `std/text/boxing` |
| `std::util` | `std/core/util` |
| `std::path` | `std/io/path` |

## FFI layering

Raw foreign bindings live **once**, in dedicated binding modules under
`axle/ffi/`; every consumer goes through `use std::ffi::…`:

- `ffi/libc/{mem,fs,cstr}.axle` — libc bindings (`malloc` / `free` /
  `memcpy`, file I/O, C-string helpers).
- `ffi/libm.axle` — libm transcendentals (`sqrt`, `cbrt`, `tanh`, …);
  a sibling of `libc` (separate library), bindings unprefixed (the
  `libm::` namespace qualifies).
- `ffi/runtime.axle` — `axle_rt_*` runtime shims (filesystem metadata,
  cwd / exe-path; see [`../runtime/README.md`](../runtime/README.md)).

Three watchdogs hold the layering: `check_single_libc_binding.sh` (one
`@link_name` binding per libc/libm symbol, under `ffi/`),
`check_no_raw_ptr_outside_unsafe.sh` (every `as ptr` cast in `.axle`
sources sits in an `unsafe { … }` block), and
`check_facade_delegates.sh` (a stateless static façade class — `System`,
`Random`, … — never re-declares a `extern "C" fn` its module already exposes
as a free fn; it delegates, so one FFI symbol keeps one Axle-side
contract).

## Dispatch doctrine — who is the subject of the action?

Every stdlib surface answers one question: *who is the subject?* The
same rule that governs the compiler's `method`-vs-`free-fn` choice
(CONV-010/011) governs the library's shape.

- **Free function** — `f(subject, …)` — when the value is *transformed*
  and there is no stateful carrier. The first parameter is the subject,
  not a receiver that owns coherent state. `std/text` is the archetype:
  `__stringConcat(a, b)`, `bytesToString(buf, len)` — pure byte
  operations over a passed-in `string`. `copy(src, dst)` in `std/io`
  transfers between two streams; neither owns the transfer.
- **Instance method** — `obj.action(…)` — when the receiver *is* the
  subject and owns the mutable state the call reads or writes. A
  `FileInputStream` owns its handle and position; `read()` / `skip(n)`
  are about that object. The body-bearing stream / collection classes
  are the archetype.
- **Static method (façade)** — `Class.action(…)` — a stateless namespace
  that *delegates* to a module free fn or native shim, carrying no
  instance state. `Math::sqrt(x)`, `System::getProperty(k)`, `I32::max()`,
  `BufferedReader.open(path)`. `check_facade_delegates.sh` enforces that
  a façade never re-declares a `extern "C" fn` its module already exposes —
  one FFI symbol keeps one Axle-side contract.
- **Static factory** — `Class.fromX(v)` / `Class.open(…)` — a *named
  conversion* constructor when a bare `new` would be ambiguous or a
  conversion reads better as a verb (`from(s)`; `of` is reserved).

The choice is never "everything is a method". A numeric boxing helper
(`I32::parse`) is static because there is no `I32` instance; a stream
read is an instance method because the stream is the subject; a string
slice is a free fn because the `string` is plumbing, not a stateful
owner.

## Conventions

- `new Foo()` direct — no `xxxNew` factory.
- Handle classes carry a single `handle : i64` field (§2.2 layout marker — the root `Object` in `runtime/lang` is the only `i32` case). An explicit `constructor(...)` is required **only** when the ctor takes parameters; sema synthesises an implicit zero-arg ctor when none is declared (the `new Foo()` call then routes to the native `_new` directly). Exception classes carry zero fields.
- Throwing ABI: `(args..., err : *mut AxleException) -> T` with direct return. `err` is kept for binary compat but ignored — exceptions flow through `AxleException::raise`.
- Naming: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on sets/maps; `from(s)` for string factories (`of` is reserved).

## Sema-level enforcement

- `throw X(...)` requires `X` to descend from `Exception` (E0001 with hint when not). Bare classes are rejected.
- Checked exceptions (`IOException` / `ParseException` / `InterruptedException` / `TimeoutException` families) require an enclosing `!` error-set declaration or a `catch`; the `RuntimeException` family and bare unchecked classes propagate silently (E0005).
- `resolve_type` lazy-synthesises stdlib classes referenced by `Named { name }` in a `!` error set / `catch` / `:` supertype clause — no `use` needed for exception types.

## Modules

| Doc | Covers |
|---|---|
| [`lang.md`](lang.md) | Exception subclass cascade (roots in [`../runtime/lang.md`](../runtime/lang.md)) |
| [`core.md`](core.md) | `std/core/ascii`, `std/core/bits`, `std/core/bytes`, `std/core/checks`, `std/core/util` (`Pair` / `Optional`) |
| [`io.md`](io.md) | `std/io` (File / BufferedReader / BufferedWriter / PrintWriter / Scanner / 4 streams) + `std/io/path` |
| [`text.md`](text.md) | `std/text` + `boxing` + `regex` + `csv` + `json` + `encoding` + `escape` + `uuid` + `url` + `version` + `hashing` + `checksum` |
| [`numeric.md`](numeric.md) | `std/numeric/math` + `std/numeric/random` |
| [`time.md`](time.md) | `std/time` + `std/time/datetime` (`LocalDateTime`) |
| [`system.md`](system.md) | `std/system` + `process` + `cli` + `env` + `log` + `sysinfo` |
| [`concurrent.md`](concurrent.md) | Threads / locks / channels / atomics / latches / semaphores |
| [`net.md`](net.md) | `std/net` (TCP + HTTP + InetAddress) + `std/net/dns` |
| [`collections.md`](collections.md) | Monomorphised `ArrayList<T>` / `HashSet<T>` / `HashMap<K, V>` |

## Prelude — auto-imported names

`axle/prelude.toml` is the single source of truth. The prelude is the *language vocabulary*, not the library: the exception hierarchy, `String`, and the system/process + primitive-conversion facades stay auto-imported; collections, I/O streams, net, concurrent primitives, regex, time, boxing wrappers, and `Pair` / `Optional` / `Path` all require an explicit `use std::<module>::<Name>;`. Three sections:

- `[free_functions]` — bare names callable without `use`: `exit`, `sleep`,
  `now`, `nanoTime` (`std/system`) and `argc`, `hasEnv`, `pid`, `parentPid`
  (`std/system/process`). Only primitive-typed natives are auto-imported; the
  string-returning helpers (`osName` / `osArch` / `*Separator`, `cwd` /
  `getEnv` / …) stay behind `use` until the `AxleString` return ABI is
  unified. Math / Random / Time / Text free fns are **not** auto-imported
  (collisions too easy — use `Math::sqrt(x)` or `use std::numeric::math`).
- `[types]` — bare-name resolvable types: `Console` (`runtime/console`),
  `String` (`std/text`), and the exception hierarchy (`Object` and the
  throwable root `Exception` from `runtime/lang`, the rest from `std/lang`).
  `Pair` / `Optional` / `Array` / `ArrayList` / `HashMap` / `HashSet` / `Path`
  are library types and need an explicit `use`; `Task` / `Future` are built-in
  type wrappers (`spawn` mints `Task<T>`, an `async fn` call mints
  `Future<T>`) needing no `use`.
- `[builtin_classes]` — auto-synthesised + static-style dispatch:
  `Console` (`runtime/console`); the static-utility facades `Math`, `System`,
  `Random`, `Async`; the process facades `ProcessBuilder`, `Process`; and the
  primitive-conversion facades `I32` / `I64` / `F64` / `Bool`
  (`std/text/boxing`). Library classes (`StringBuilder` / `Scanner` / `Pattern`
  / `LocalDateTime` / stream + net + concurrent classes) need an explicit
  `use`.
- `[internal]` — compiler-lowered fns (prefix `__`): `__string_concat` (`std/text`), `__array_index_get` / `__array_index_set` (`std/collections`). The `spawn` / `await` lowering is built into sema, not a prelude entry.

## How metadata + bitcode are linked in

`axle_stdlib/build.rs` compiles every `axle/**.axle` module with the in-tree compiler (build-time dogfood), embeds the resulting bitcode into the crate as `STDLIB_BITCODE`, and bincode-serialises the per-class metadata into `STDLIB_METADATA`. Both blobs are surfaced as `pub const` byte slices.

`axle_cli::pipeline` deserialises `STDLIB_METADATA` (+ `RUNTIME_METADATA`) **once per process** behind a `OnceLock` — through `StdlibMetadata::decode_checked`, which verifies each blob's `schema_version` against `CURRENT_SCHEMA_VERSION` (a stale or corrupt embedded blob is a typed `MetaDecodeError`, surfaced as the "binary is corrupt, reinstall" case rather than a raw bincode panic) — and feeds the merged class table to `AnalyzeOptions::with_stdlib`. `axle_codegen::Compiler::link_with_stdlib` links the user bitcode against `STDLIB_BITCODE` before `lld` runs.

The blob is bincode — positional and not self-describing — so a shape change is not read short, it is read *wrong*. One entry per bump of `CURRENT_SCHEMA_VERSION`, naming what moved and what the mis-decode would have cost, lives in [`crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md`](../../../crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md); read it before bumping, and add an entry when you do.

The public reference the docs site under `web/` renders is generated by the `axle_doc` binary into `web/apps/docs/src/content/reference/` — one JSON per module plus `index.json`, produced by `pnpm gen` (`gen:reference`). That crate walks the same `crates/5-stdlib/axle_stdlib/axle/` tree and extracts doc-comments via `axle_lexer`. The markdown under `docs/src/stdlib/reference/` is gitignored generated output and is not what the site reads.

### The staleness guard

Both blobs enter a driver at **link** time, so `cargo build -p axle_stdlib` refreshes them without relinking the `axle.exe` already in `target/`: that binary keeps compiling against the stdlib as it was before the edit. `decode_checked` cannot see this — the schema is unchanged and the blob is well-formed; only the *facts* are old. A method whose `!` throws list grew is compiled as if it threw nothing, so sema raises no E0005 and codegen emits no post-call poll, and a checked exception is silently swallowed.

`build_modules/fingerprint.rs` closes that window. It is compiled into **both** `build.rs` and `src/lib.rs`, so producer and consumer share one digest algorithm by construction:

- `build.rs` hashes every input under `fingerprint::SOURCE_ROOTS` (`axle/`, `native/`, `build.rs`, `build_modules/`) and stamps the digest into the crate as `STDLIB_SOURCE_FINGERPRINT`, alongside the tree it read from (`STDLIB_SOURCE_DIR`). The stamp resolves when `src/lib.rs` compiles — the same moment the blobs are `include_bytes!`'d — so digest and blobs are always one snapshot.
- `axle_stdlib::source_drift()` re-hashes that tree at run time. `axle_cli::stdlib_guard::ensure_fresh_stdlib` calls it once at startup, for the commands that read stdlib contracts (`build` / `run` / `check` / `bench` / `profile`; `new` and `fmt` never load metadata), and refuses to compile against a binary whose embedded stdlib has diverged from the source tree.

The digest is **content**-addressed, never mtime-addressed: a `git checkout` or a `touch` rewrites mtimes without changing a byte, and an mtime comparison would reject a binary that is in fact correct. Every failure to read the tree degrades to `SourceDrift::Unavailable` (the installed-compiler case, where the sources were never there), so the guard can report staleness but never invent it.

`SOURCE_ROOTS` is also what `build.rs` feeds to `cargo:rerun-if-changed=`, so cargo's rebuild trigger and the guard's watch set are one declaration and cannot drift apart.

## See also

- [`../runtime/`](../runtime/) — pre-loaded modules (`Object`, `Exception`, `Closeable`, `Console`)
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — sema integration
- `crates/5-stdlib/axle_stdlib/README.md` — crate-side overview
- `crates/6-tools/axle_doc/README.md` — public reference generator
