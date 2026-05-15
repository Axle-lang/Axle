# axle_stdlib

Standard library shipped with the Axle compiler. Two halves linked
into every Axle binary:

- `axle/<group>/<name>.axle` — the user-facing API (classes, free
  functions, `native fn` declarations).
- `native/<group>/<name>.rs` — Rust impls bound to those
  `native fn`s through the `#[axle_native]` proc-macro. Mirrors
  the `axle/` group structure 1-for-1.

The build pipeline (`build.rs`) walks `axle/` recursively, lex /
parse / sema each `.axle`, scans the matching
`native/<group>/<name>.rs` for `#[axle_native]` exports, and fails
the build if the two diverge. A green `cargo build -p axle_stdlib`
is proof of stdlib coherence.

The on-disk groups (`lang`, `core`, `text`, `io`, `net`, `system`,
`time`, `numeric`, `concurrent`, `collections`) are also the user-
visible path prefixes. A file at `axle/text/regex.axle` is reached
as `use std::text::regex`. When a group's own umbrella file shares
the group name (`axle/io/io.axle`, `axle/system/system.axle`,
`axle/text/text.axle`, …) the path collapses to the umbrella
(`std/io`, `std/system`, `std/text`). The FFI mangling keys on the
trailing stem only, so the on-disk group is purely user-facing
organisation — it does not appear in symbol names.

The canonical surface inventory lives in
`.claude/audit/api/stdlib.md` and `.claude/audit/api/runtime.md`.
This README is a navigation map; for signatures, throws clauses
and gap status read the audit docs.

## Module map

| Path | Highlights |
|---|---|
| `std/lang` | Exception subclass cascade. `RuntimeException` parents the unchecked branch (9 subclasses); `IOException` parents the IO branch (5 subclasses); `InterruptedException` / `TimeoutException` / `ParseException` stand alone. Roots (`Object` / `Throwable` / `Exception` / `Error`) live in `runtime/lang`. |
| `std/core/util` | `Pair<A, B>`, `Optional<T>` — pure-Axle generics, no FFI. Lambda-driven `map` / `filter` / `ifPresent` deferred. |
| `std/core/checks` | `requireTrue` / `requireFalse` / `requirePositive` / `requireNonNegative` / `requireInRange` / `requireNonEmpty` / `checkState` / `fail`. Precondition helpers throwing `IllegalArgumentException` / `IllegalStateException`. |
| `std/core/bits` | popcount, leading / trailing zeros, byte swap, rotate, bit reverse, `isPowerOfTwo`, `nextPowerOfTwo` (i32 + i64). |
| `std/core/ascii` | ASCII predicates (`isAlpha` / `isDigit` / `isWhitespace` / `isHexDigit` / …) + ASCII case folding over a `i32` codepoint. Non-ASCII → `false` on predicates, identity on folding. |
| `std/io` | Class-based stream + file API : `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`. All implement `Closeable`. |
| `std/io/path` | `class Path` — handle-backed filesystem path. Factories (`Path.from`, `Path.cwd`, `Path.exe`), navigation (`parent`, `join`, `fileName`, `extension`, `stripExtension`, `normalize`, `isAbsolute`), I/O (`readText`, `writeText`, `appendText`, `mkdir(s)`, `rename`, `copy`, `delete`). |
| `std/text` | 32 free fns over `string` (length / substring / trim / case / search / replace / repeat / reverse / equals / compare / parse / format) + `class StringBuilder` (mutable buffer behind a `Mutex<String>` handle). |
| `std/text/boxing` | Static-utility classes `Integer` / `Long` / `Double` / `Boolean` (parse / toString / radix conversions / min / max values). |
| `std/text/regex` | `Pattern` (compiled, `Closeable`) + `Matcher`. Anchored `matches`, unanchored `find`, `replaceAll` / `replaceFirst` / `split`. |
| `std/text/csv` | RFC 4180 single-row parser : `csvFieldCount`, `csvField(line, idx)`, `csvEncode`, `csvJoin2`/`3`/`4`. |
| `std/text/json` | `jsonValidate` (recursive-descent, no `serde_json` dep) + escape / stringify helpers. |
| `std/text/encoding` | Hex (lowercase, no spaces) + base64 std (`+/`, padded) + base64url (`-_`, no padding). RFC 4648 vectors. Decoders throw `ParseException`. |
| `std/text/escape` | Context escapers : `htmlEscape` / `htmlAttrEscape` / `htmlUnescape`, `shellQuotePosix` / `shellQuoteWindows`, `sqlEscapeLiteral` (not a prepared-statement substitute). |
| `std/text/uuid` | RFC 4122 v4. `uuidV4` (canonical 36 chars), `uuidV4Hex` (32 chars), `uuidIsValid`, `uuidNormalize`. SplitMix64-seeded — NOT for crypto tokens. |
| `std/text/url` | RFC 3986 percent-encoding (std + form variant), full URL decomposition. |
| `std/text/version` | Strict SemVer 2.0.0 — major / minor / patch / prerelease / build / isValid / compare. |
| `std/text/hashing` | FNV-1a, djb2, SipHash (`hashString`, per-process seed), Boost-style `hashCombine`. |
| `std/text/checksum` | CRC32 (IEEE 802.3, table-driven) + Adler-32 with streaming `*Update` variants. |
| `std/numeric/math` | Free fns + `class Math` facade. 37 entry points : constants (`pi` / `e` / `tau`), per-width `abs` / `min` / `max`, `pow` / `sqrt` / `cbrt` / `exp` / `ln` / `log2` / `log10` / `hypot`, full trig + inverse + hyperbolic, `floor` / `ceil` / `round` / `trunc`, `sign` / `isNaN` / `isInfinite` / `isFinite`. IEEE 754 semantics, no throws. |
| `std/numeric/random` | Process-wide xoshiro256** PRNG (auto-seeded from `nanoTime()`). Free fns + `class Random` facade. `seed` / `nextI32` / `nextI64` / `nextF64` / `nextBool` / `nextRangeI32` / `nextRangeI64`. |
| `std/time` | i64 millis arithmetic (`instantNow`, `instantPlusMillis`, …, saturating). Duration converters (seconds / minutes / hours). `monotonicNanos()`. `class Instant` / `class Duration` deferred. |
| `std/time/datetime` | UTC calendar formatting + parsing (Howard Hinnant). `class LocalDateTime` + free fns. `formatIso8601` / `formatDate` / `formatTime` / `formatHttpDate`, component extractors, `buildEpochMillis`, `parseIso8601`. |
| `std/system` | Free fns + `class System` facade. `now`, `nanoTime`, `osName`, `osArch`, `osVersion`, line / file / path separators, `exit`, `sleep`, `gc` (no-op), in-process `getProperty` / `setProperty`. |
| `std/system/process` | `cwd`, `chdir`, `argc`, `argAt`, `programName`, env (`getEnv` / `hasEnv` / `setEnv` / `unsetEnv` / `envOrDefault`), `pid`, `parentPid`, `exit`, `abort`. + `class ProcessBuilder` / `class Process implements Closeable`. |
| `std/system/cli` | Minimal argv parser : `argParseFlag`, `argParseOption`, `argHasOption`, `argFirstPositional`. |
| `std/system/env` | OS-standard dirs : `homeDir`, `tempDir`, `configDir`, `cacheDir`, `dataDir`, `currentExe`. XDG / Apple / Win conventions. |
| `std/system/log` | Leveled stderr logger (`TRACE` 0 / `DEBUG` 10 / `INFO` 20 / `WARN` 30 / `ERROR` 40). AtomicI32 gate so below-threshold calls short-circuit before formatting. |
| `std/system/sysinfo` | `cpuCount`, `pageSize`, `hostname`, `username`, `currentExe`. `totalMemory` / `availableMemory` return 0 (no platform-agnostic fast path without an extra dep). |
| `std/concurrent` | `Thread`¹, `ReentrantLock`², `UnboundedChannel` / `BoundedChannel` (`Channel extends Closeable`), `ThreadPoolExecutor`¹, `AtomicInteger` / `AtomicLong` / `AtomicBoolean`, `CountDownLatch`, `ReadWriteLock`, `Semaphore`, interfaces `Runnable` / `Condition` / `Executor`. |
| `std/net` | `Socket` / `ServerSocket` / `HttpClient` / `HttpRequest` / `HttpResponse` / `InetAddress` (handle-table TCP + HTTP). |
| `std/net/dns` | `dnsResolve` (throws `IOException`), `dnsResolveAny`, `isReachable(host, port, timeoutMs)`, `isIpv4Literal` / `isIpv6Literal` / `isLoopback`. |
| `std/collections` | Monomorphised generic collections: `ArrayList<T>` / `HashSet<T>` over `T ∈ {i32, i64, f64, string}`, `HashMap<K, V>` over `K ∈ {i32, i64, string}` × `V ∈ {i32, i64, f64, string}`. Sema clones the methods per-instantiation; Rust ships one `#[axle_native]` per `(class, T-or-K×V, method)` triple via `paste!`-generated wrappers in `native/collections/generic.rs`. Backed by `parking_lot::Mutex<Vec<…>>` / `Mutex<HashSet<…>>` / `Mutex<HashMap<…>>` through the handle registry. |
| `runtime/console` | `class Console` — typed stdio (`print` / `println` / `printI32` / `printlnI32` / `printI64` / `printlnI64` / `printF64` / `printlnF64` / `printBool` / `printlnBool` / `error` / `errorln` / `readLine` / `readI64` / `flush`). Lives in `axle_runtime`. |
| `runtime/lang` | `class Object` / `class Throwable` / `class Exception(code, message)` / `class Error` / `interface Closeable`. Lives in `axle_runtime`. |

¹ Stub — needs the Runnable callback ABI (closure conversion + reverse-FFI dispatch table). `start` / `execute(Runnable)` are no-ops today.
² Stub — `lock()` releases its parking_lot guard immediately, no per-thread bookkeeping across the FFI boundary. `isLocked()` reads `false`.

## Conventions

- **Construction**: `new Foo(args)` only — no `xxxNew` factory function. Classes that take no constructor parameters get an implicit zero-arg ctor synthesised by sema (the `new Foo()` call routes straight to the `_new` native).
- **Handle field**: every class has a single `handle : i32` slot (the §2.2-mandated layout marker). Native methods take it as their first param. Exception classes carry zero fields.
- **Naming**: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on sets / maps; `from(s)` for string factories (`of` is reserved); typed-suffix overloads (`absI32` / `absI64` / `absF64`) since the FFI has no overload resolution.
- **Static-style dispatch**: `Math.sqrt(x)` desugars to `(new Math()).sqrt(x)` — the handle is allocated as 0 and the method ignores it. Same pattern for `System`, `Random`, `Integer`, `Long`, `Double`, `Boolean`, `Path`.

## Prelude — auto-imported names

`axle/prelude.toml` is the single source of truth. Three sections :

- `[free_functions]` — bare names callable without `use` : `exit`, `sleep`, `now`, `nanoTime`, `argc`, `hasEnv`, `pid`, `parentPid`. Math / Random / Time / Text free fns are **not** auto-imported (`pow`, `round`, `seed`, `sin` collide too easily with user code — use `Math.sqrt(x)` etc. or `use std::numeric::math` for the qualified form).
- `[types]` — bare-name resolvable types : `Pair`, `Optional`, `String`, `Array`, `ArrayList`, `HashMap`, `HashSet`, `Future`, `AsyncFuture`, and the whole exception hierarchy.
- `[builtin_classes]` — auto-synthesised + static-style dispatch : `Console`, `Path`, `Integer`, `Long`, `Double`, `Boolean`, `Math`, `System`, `Random`, `LocalDateTime`, `StringBuilder`, `Scanner`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `FileInputStream`, `FileOutputStream`, `HttpRequest`, `HttpResponse`, `InetAddress`, `CountDownLatch`, `ReadWriteLock`, `Semaphore`, `ProcessBuilder`, `Pattern`.

## ABI

### Free functions

`__axle_stdlib_<stem>_<name>(args…)` — `<stem>` is the trailing
path segment of the module (`math`, `regex`, `process`, …), so
moving a file between groups doesn't change its symbol.

### Class methods

`__axle_stdlib_<stem>_<ClassName>_<methodName>(handle, args…)` —
the handle is the first argument, then user-declared args.
Constructors are spelled `_new` (`__axle_stdlib_io_File_new`).

### Exceptions — TLS, not bool-return

`AxleException` is a **zero-sized type** : it exists only as
`*mut AxleException` for binary compatibility. The actual
exception payload travels through a thread-local slot owned by
`axle_runtime::marshal` (`AxleException::raise` writes,
codegen's `eh_poll` shim reads). A throwing native therefore has
the shape :

```rust
fn __axle_stdlib_…(…, _err: *mut AxleException) -> T { … }
```

The return type is the **direct value type** (not `bool`), and
the `_err` parameter is ignored. Codegen wraps every call site
in an `eh_poll` check against the TLS slot.

Class-name constants for `raise` calls live in
`axle_hir::stdlib_metadata::exception_class_name` so the Rust
and HIR sides never drift : `IO_EXCEPTION`, `FILE_NOT_FOUND`,
`PARSE_EXCEPTION`, `INDEX_OUT_OF_BOUNDS`, `ILLEGAL_ARGUMENT`,
`NULL_POINTER`, `ARITHMETIC`, `NO_SUCH_ELEMENT`,
`UNSUPPORTED_OPERATION`.

### Sema enforcement

- `throw new X(...)` rejects `X` unless it descends from
  `Exception` (E0001 with hint).
- Checked exceptions (`IOException` / `ParseException` /
  `InterruptedException` / `TimeoutException` families) require
  an enclosing `throws` clause or `catch` (E0005). The
  `RuntimeException` family and bare unchecked classes propagate
  silently.
- `resolve_type` lazy-synthesises stdlib classes referenced by
  `Named { name }` in `throws` / `catch` / `extends` — no `use`
  needed for exception types.

## Build artefacts

The build script emits two blobs into `OUT_DIR` :

- `stdlib.bc` — merged LLVM bitcode of every non-native function
  body. `axle_cli::pipeline` `include_bytes!`s this and links it
  into the user binary.
- `stdlib_meta.bin` — bincode-serialized `StdlibMetadata`
  (modules, prelude, exception classes, internal-role table).
  Sema reads it once per process.

Both are reachable through `STDLIB_BITCODE` and
`STDLIB_METADATA` constants exported from `src/lib.rs`.

## Testing

```bash
cargo test -p axle_stdlib       # FFI shim unit tests + API inventory
cargo test --workspace          # full suite incl. 31 Euler problems
```

The API inventory test cross-checks `tests/api_inventory.rs`
against the audit docs and fails the build if a `.axle` file
gains or loses a `native fn` without the audit being updated.

## Open gaps

Tracked in `.claude/audit/api/stdlib.md`'s "Known gaps and
incoherencies" table. Highlights :

1. `Console.println(boolean)` prints `-1` for `true` — codegen
   bool→i32 sign-extension. Use `printlnBool` until fixed.
2. `Thread.start()` / `ThreadPoolExecutor.execute(Runnable)` —
   need the Runnable callback ABI (closure conversion +
   reverse-FFI).
3. `ReentrantLock.lock()` releases its guard immediately — no
   per-thread bookkeeping across FFI.
4. Lambda-driven `Optional.map` / Stream API — gated on lambdas.
5. `interface InputStream` / `OutputStream` / `Reader` / `Writer`
   — gated on interface dispatch.
6. `enum HttpMethod` and other enums-with-data — gated on enum
   lowering.
7. `class Instant` / `class Duration` / `ZonedDateTime` — free-fn
   form covers the basics today.
8. Throwing-i32-return on static methods (`InetAddress.getByName`
   etc.) — worked around with non-throwing variants + handle 0
   sentinel.
9. Field inheritance — subclass declared `class IOException
   extends Exception { }` does NOT inherit `code` / `message`.
   Gated on `stdlib_meta.bin` carrying parent field tables.
