# stdlib — `std/*` modules

33 `.axle` modules under `crates/axle_stdlib/axle/`, mirrored by Rust shims under `crates/axle_stdlib/native/` (~630 `#[axle_native]` exports).

Module paths mirror the on-disk layout: `axle/text/regex.axle` → `std/text/regex`, reachable from user code via `use std::text::regex`. When a group's own `.axle` file shares the group name (`axle/io/io.axle`), the path collapses to the umbrella (`std/io`).

Native pairs at `crates/axle_stdlib/native/<group>/<stem>.rs`. The FFI mangling keys on the trailing path segment alone, so the symbol shape (`__axle_stdlib_<stem>_*`) is unchanged from the pre-hierarchy build.

## Conventions

- `new Foo()` direct — no `xxxNew` factory.
- Handle classes carry a single `handle : i64` field (§2.2 layout marker — the root `Object` in `runtime/lang` is the only `i32` case). An explicit `constructor(...)` is required **only** when the ctor takes parameters; sema synthesises an implicit zero-arg ctor when none is declared (the `new Foo()` call then routes to the native `_new` directly). Exception classes carry zero fields.
- Throwing ABI: `(args..., err : *mut AxleException) -> T` with direct return. `err` is kept for binary compat but ignored — exceptions flow through `AxleException::raise`.
- Naming: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on sets/maps; `from(s)` for string factories (`of` is reserved).

## Sema-level enforcement

- `throw new X(...)` requires `X` to descend from `Exception` (E0001 with hint when not). Bare classes are rejected.
- Checked exceptions (`IOException` / `ParseException` / `InterruptedException` / `TimeoutException` families) require an enclosing `throws` clause or `catch`; the `RuntimeException` family and bare unchecked classes propagate silently (E0005).
- `resolve_type` lazy-synthesises stdlib classes referenced by `Named { name }` in `throws` / `catch` / `extends` — no `use` needed for exception types.

## Modules

| Doc | Covers |
|---|---|
| [`lang.md`](lang.md) | Exception subclass cascade (roots in [`../runtime/lang.md`](../runtime/lang.md)) |
| [`core.md`](core.md) | `std/core/ascii`, `std/core/bits`, `std/core/checks`, `std/core/util` (`Pair` / `Optional`) |
| [`io.md`](io.md) | `std/io` (File / BufferedReader / BufferedWriter / PrintWriter / Scanner / 4 streams) + `std/io/path` |
| [`text.md`](text.md) | `std/text` + `boxing` + `regex` + `csv` + `json` + `encoding` + `escape` + `uuid` + `url` + `version` + `hashing` + `checksum` |
| [`numeric.md`](numeric.md) | `std/numeric/math` + `std/numeric/random` |
| [`time.md`](time.md) | `std/time` + `std/time/datetime` (`LocalDateTime`) |
| [`system.md`](system.md) | `std/system` + `process` + `cli` + `env` + `log` + `sysinfo` |
| [`concurrent.md`](concurrent.md) | Threads / locks / channels / atomics / latches / semaphores |
| [`net.md`](net.md) | `std/net` (TCP + HTTP + InetAddress) + `std/net/dns` |
| [`collections.md`](collections.md) | Monomorphised `ArrayList<T>` / `HashSet<T>` / `HashMap<K, V>` |

## Prelude — auto-imported names

`axle/prelude.toml` is the single source of truth. Three sections:

- `[free_functions]` — bare names callable without `use` (`exit`, `sleep`, `now`, `nanoTime`, `argc`, `hasEnv`, `pid`, `parentPid`). Math / Random / Time / Text free fns are **not** auto-imported (collisions too easy — use `Math.sqrt(x)` or `use std::numeric::math`).
- `[types]` — bare-name resolvable types (`Pair`, `Optional`, `String`, `Array`, `ArrayList`, `HashMap`, `HashSet`, `Future`, `AsyncFuture`, full exception hierarchy).
- `[builtin_classes]` — auto-synthesised + static-style dispatch (`Console`, `Path`, `Integer`, `Long`, `Double`, `Boolean`, `Math`, `System`, `Random`, `LocalDateTime`, `StringBuilder`, `Scanner`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `FileInputStream`, `FileOutputStream`, `HttpRequest`, `HttpResponse`, `InetAddress`, `CountDownLatch`, `ReadWriteLock`, `Semaphore`, `ProcessBuilder`, `Pattern`).

## See also

- [`.claude/audit/api/stdlib.md`](../../audit/api/stdlib.md) — full per-method signatures
- [`../runtime/`](../runtime/) — pre-loaded modules (`Object`, `Throwable`, `Exception`, `Error`, `Closeable`, `Console`)
- [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md) — sema integration
