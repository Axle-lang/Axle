# stdlib — `std/*` modules

42 `.axle` modules under `crates/axle_stdlib/axle/` (37 thematic + 5 FFI-binding modules under `ffi/`), backed by Rust shims under `crates/axle_stdlib/native/` (~290 `#[axle_native]` exports across 34 source files) for the OS-boundary modules. Pure-algorithm modules (`core/*`, `text/{checksum,version,escape,hashing}`, `io/path`, …) have no native pair — they compile to bitcode like user code.

Module paths mirror the on-disk layout: `axle/text/regex.axle` → `std/text/regex`, reachable from user code via `use std::text::regex`. When a group's own `.axle` file shares the group name (`axle/io/io.axle`), the path collapses to the umbrella (`std/io`).

Native pairs at `crates/axle_stdlib/native/<group>/<stem>.rs`. The FFI mangling keys on the trailing path segment alone, so the symbol shape (`__axle_stdlib_<stem>_*`) is unchanged from the pre-hierarchy build.

## Short module-path aliases

Nested module paths also answer to a flat short spelling
(`MODULE_PATH_ALIASES` in `crates/axle_hir/src/stdlib_metadata/mod.rs`,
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
`Random`, … — never re-declares a `native fn` its module already exposes
as a free fn; it delegates, so one FFI symbol keeps one Axle-side
contract).

## Conventions

- `new Foo()` direct — no `xxxNew` factory.
- Handle classes carry a single `handle : i64` field (§2.2 layout marker — the root `Object` in `runtime/lang` is the only `i32` case). An explicit `constructor(...)` is required **only** when the ctor takes parameters; sema synthesises an implicit zero-arg ctor when none is declared (the `new Foo()` call then routes to the native `_new` directly). Exception classes carry zero fields.
- Throwing ABI: `(args..., err : *mut AxleException) -> T` with direct return. `err` is kept for binary compat but ignored — exceptions flow through `AxleException::raise`.
- Naming: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on sets/maps; `from(s)` for string factories (`of` is reserved).

## Sema-level enforcement

- `throw X(...)` requires `X` to descend from `Exception` (E0001 with hint when not). Bare classes are rejected.
- Checked exceptions (`IOException` / `ParseException` / `InterruptedException` / `TimeoutException` families) require an enclosing `throws` clause or `catch`; the `RuntimeException` family and bare unchecked classes propagate silently (E0005).
- `resolve_type` lazy-synthesises stdlib classes referenced by `Named { name }` in `throws` / `catch` / `extends` — no `use` needed for exception types.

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

`axle/prelude.toml` is the single source of truth. The prelude is the *language vocabulary*, not the library: the exception hierarchy, `String`, and the system/process facades stay auto-imported; collections, I/O streams, net, concurrent primitives, regex, time, boxing wrappers, and `Pair` / `Optional` / `Path` all require an explicit `use std::<module>::<Name>;`. Four sections:

- `[free_functions]` — bare names callable without `use`: `exit`, `sleep`, `now`, `nanoTime` (`std/system`) and `argc`, `hasEnv`, `pid`, `parentPid` (`std/system/process`). Only primitive-typed natives are auto-imported; the string-returning helpers (`osName` / `osArch` / `*Separator`, `cwd` / `getEnv` / …) stay behind `use` until the `AxleString` return ABI is unified. Math / Random / Time / Text free fns are **not** auto-imported (collisions too easy — use `Math.sqrt(x)` or `use std::numeric::math`).
- `[types]` — bare-name resolvable types: `Console` (`runtime/console`), `String` (`std/text`), and the full exception hierarchy (`Object` / `Throwable` / `Exception` / `Error` from `runtime/lang`, the rest from `std/lang`). `Pair` / `Optional` / `Array` / `ArrayList` / `HashMap` / `HashSet` / `Future` / `AsyncFuture` are library types and need an explicit `use`.
- `[builtin_classes]` — auto-synthesised + static-style dispatch, limited to the system/process facades: `Console`, `Math`, `System`, `Random`, `ProcessBuilder`, `Process`. Library classes (`Integer` / `StringBuilder` / `Scanner` / `Pattern` / `LocalDateTime` / stream + net + concurrent classes) need an explicit `use`.
- `[internal]` — compiler-lowered fns (prefix `__`): `__spawn_task`, `__await_future`, `__make_async_future` (`std/concurrent`), `__string_concat` (`std/text`), `__array_index_get` / `__array_index_set` (`std/collections`).

## How metadata + bitcode are linked in

`axle_stdlib/build.rs` compiles every `axle/**.axle` module with the in-tree compiler (build-time dogfood), embeds the resulting bitcode into the crate as `STDLIB_BITCODE`, and bincode-serialises the per-class metadata into `STDLIB_METADATA`. Both blobs are surfaced as `pub const` byte slices.

`axle_cli::pipeline` deserialises `STDLIB_METADATA` (+ `RUNTIME_METADATA`) **once per process** behind a `OnceLock` and feeds the merged class table to `AnalyzeOptions::with_stdlib`. `axle_codegen::Compiler::link_with_stdlib` links the user bitcode against `STDLIB_BITCODE` before `lld` runs.

The public mdBook reference under `docs/src/stdlib/reference/` is generated by the `axle_doc` binary; that crate walks the same `crates/axle_stdlib/axle/` tree and extracts doc-comments via `axle_lexer`.

## See also

- [`../runtime/`](../runtime/) — pre-loaded modules (`Object`, `Throwable`, `Exception`, `Error`, `Closeable`, `Console`)
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — sema integration
- `crates/axle_stdlib/README.md` — crate-side overview
- `crates/axle_doc/README.md` — public reference generator
