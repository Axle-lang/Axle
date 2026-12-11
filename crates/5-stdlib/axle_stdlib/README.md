# axle_stdlib

The standard library, linked into every Axle binary.

Several dozen `.axle` modules under `crates/5-stdlib/axle_stdlib/axle/`, mirrored by their `#[axle_native]` Rust shims under
`crates/5-stdlib/axle_stdlib/native/`. Linked into every Axle binary.

```
crates/5-stdlib/axle_stdlib/
├── axle/<group>/<name>.axle    # user-facing API (classes, free fns, extern "C" fn decls)
└── native/<group>/<name>.rs    # Rust impls bound via #[axle_native]
```

## Module paths

Module paths mirror the on-disk layout: `axle/text/regex.axle` → `std/text/regex`, reachable from user code via
`use std::text::regex`.

When a group's own `.axle` file shares the group name (`axle/io/io.axle`), the path **collapses** to the umbrella (
`std/io`).

The FFI mangling keys on the **trailing path segment alone**, so the symbol shape is `__axle_stdlib_<stem>_*` —
moving a file between groups does not change its symbol.

## Coherence

`build.rs` walks `axle/` recursively, lex / parse / sema each `.axle`, scans the matching `native/<group>/<name>.rs` for
`#[axle_native]` exports, and fails the build if the two diverge. A green `cargo build -p axle_stdlib` is **proof of
stdlib coherence**.

## Conventions

- **Construction**: `new Foo()` direct — no `xxxNew` factory. An explicit `constructor(...)` is required **only** when
  the ctor takes parameters; sema synthesises an implicit zero-arg ctor when none is declared (the `new Foo()` call then
  routes to the native `_new` directly). Exception classes carry zero fields.
- **Handle field**: every handle class has a single `handle : i64` field (the root `Object` in `runtime/lang`, a
  layout marker, is the only `i32` case). Native methods take it as their first param.
- **Throwing ABI**: `(args..., err : *mut AxleException) -> T` with direct return. `err` is kept for binary compat but
  ignored. A native raises through `AxleException::raise` into the runtime slot `axle_runtime::exception` owns
  (`exception/slot.rs`); a foreign declaration is not a tagged function, so its call site probes `axle_has_exception`.
  A tagged Axle caller moves the failure from the slot into the failure record it owns and propagates it as a tag in
  the return value. See [`docs/internal/codegen/lowering/exceptions.md`](../../../docs/internal/codegen/lowering/exceptions.md).
- **Surface convention** — one question, *who is the subject?*: an operation about one value is a method on it
  (`x.sqrt()`, `n.abs()`); one with state between two calls is a class (`Random`, `Async`, `ProcessBuilder`,
  `Process`, `Console`); one that is neither is a free function of a module (`math::pi()`, `json::parse(s)`).
  `Float` / `Char` are class-form only for their producers (`Float::parse`, `Char::fromI32`); the receiver gate
  admits `f32` and `char`, so their value operations (`x.sqrt()`, `c.toI32()`) are methods. A
  fieldless namespace class is not written: there is no `Math`, `System`, `I32`, `I64`, `F64` or `Bool`. See
  [`docs/internal/stdlib/surface-convention.md`](../../../docs/internal/stdlib/surface-convention.md).
- **Naming**: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on
  sets/maps; `from(s)` for string factories (`of` is reserved); typed-suffix overloads (`absF32`) and type-prefixed
  bounds (`i32Min` / `i64Max` / `f64NotANumber`), since the FFI has no overload resolution.

## Sema enforcement

- `throw X(...)` requires `X` to descend from `Exception` (E0001 with hint when not). Bare classes are rejected.
- The error model is `!`: a function declares the exceptions it can raise in its `! E` error set
  (`fn read() : i32 ! IOException`). Every reachable `throw` must be attested in the error set or caught (E0005) —
  sema is strict, even for the `RuntimeException` family, and it is strict on both sides of the stdlib seam: a stdlib
  `.axle` source is held to the same rule as a program.
- `resolve_type` lazy-synthesises stdlib classes referenced by `Named { name }` in a `! E` error set / `catch` /
  `:` supertype clause — no `use` needed for exception types.

## Module groups

| Group                               | Surface                                                                                                                                                                       |
|-------------------------------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `std/lang`                          | Exception subclass cascade (roots live in `runtime/lang`)                                                                                                                     |
| `std/core/{ascii,bits,bytes,checks,util}` | ASCII predicates, integer bit ops, shared byte primitives, precondition helpers, `Pair` / `Optional`                                                                                                  |
| `std/io` + `std/io/path`            | `File` / `BufferedReader` / `BufferedWriter` / `PrintWriter` / `Scanner` / `FileInputStream` / `FileOutputStream` / `ByteArrayInputStream` / `ByteArrayOutputStream` / `Path` |
| `std/text` + sub-modules            | strings + `StringBuilder`, boxing (`Float`/`Char`), `regex`, `csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`, `checksum`        |
| `std/numeric/{math,random}`         | Math free fns + `class Random` facade                                                                                                                                          |
| `std/time` + `std/time/datetime`    | i64 millis arithmetic, `LocalDateTime`                                                                                                                                        |
| `std/sys` + sub-modules             | OS info and target facts, `process`, `cli`, `env`, `sysinfo`                                                                                                                  |
| `std/system/log`                    | logging — the one module under `system/`, which is a different path from `sys/`                                                                                               |
| `std/concurrent`                    | `Thread`, `ReentrantLock`, `ReadWriteLock`, channels, atomics, latches, semaphores, the `Async` facade — every waiting verb declared `@wait(parks)` |
| `std/net` + `std/net/dns`           | `Socket` / `ServerSocket` / `HttpClient` / `InetAddress` / `dns`                                                                                                              |
| `std/collections`                   | Monomorphised `ArrayList<T>` / `HashSet<T>` / `HashMap<K, V>`                                                                                                                 |

Canonical per-method inventory: the `.axle` sources under `crates/5-stdlib/axle_stdlib/axle/`, rendered into the docs
site's reference pages by `crates/7-dev/axle_doc/` at site build time (its output is generated and gitignored).

## Prelude — auto-imported names

`axle/prelude.toml` is the single source of truth. The prelude is the *language vocabulary*, not the library — only the
exception hierarchy, `String`, and the stateful / conversion facades stay auto-imported. Four sections:

- `[free_functions]` — bare names callable without `use` (`exit`, `sleep`, `now`, `nanoTime`, `argc`, `hasEnv`, `pid`,
  `parentPid`). Math / Random / Time / Text free fns are **not** auto-imported (would collide too easily; reach the
  receiver form `x.sqrt()` or the module `use std::numeric::math` → `math::pi()`).
- `[types]` — bare-name resolvable types: `Console`, `String`, and the exception hierarchy (`Object`,
  `Exception`, `RuntimeException`, `IOException`, …). Library types (`Pair`, `Optional`, `ArrayList`,
  `HashMap`, `HashSet`, `Path`, …) need an explicit `use`; `Future` is the built-in wrapper minted by `spawn` / an
  `async fn` call (no `use`).
- `[builtin_classes]` — auto-synthesised, `Class.method(args)` routed to a `__`-prefixed dispatch id when one exists
  (`Console`, `Random`, `Async`, `ProcessBuilder`, `Process`, and the conversion facades `Float`, `Char`).
- `[internal]` — compiler-lowered stdlib fns (`__string_concat`, `__array_index_get`, `__array_index_set`).

## ABI

### Free functions

`__axle_stdlib_<stem>_<name>(args…)` — `<stem>` = trailing path segment of the module.

### Class methods

`__axle_stdlib_<stem>_<ClassName>_<methodName>(handle, args…)` — handle first, then user args. Constructors are spelled
`_new` (`__axle_stdlib_io_File_new`).

### Exception class names

Constants in `axle_common::lang::exception_name` so Rust and HIR never drift: `IO_EXCEPTION`, `FILE_NOT_FOUND`,
`PARSE_EXCEPTION`, `INDEX_OUT_OF_BOUNDS`, `ILLEGAL_ARGUMENT`, `NULL_POINTER`, `ARITHMETIC`, `NO_SUCH_ELEMENT`,
`UNSUPPORTED_OPERATION`.

## Build artefacts

`build.rs` emits into `OUT_DIR`:

- `stdlib.bc` — merged LLVM bitcode of every non-native function body. `axle_stdlib` `include_bytes!`s this into `STDLIB_BITCODE`, and
  `axle_cli::pipeline` links it into the user binary.
- `stdlib_meta.bin` — bincode-serialised `StdlibMetadata` (modules, prelude, exception classes, internal-role table).
  Sema reads it once per process.

Exposed via `STDLIB_BITCODE` + `STDLIB_METADATA` constants from `src/lib.rs`.

## Testing

```bash
cargo test -p axle_stdlib       # FFI shim unit tests + API inventory
cargo test --workspace          # full suite incl. Euler benches
```

The FFI-symbol inventory test (`tests/ffi_symbols.rs`) counts the `#[axle_native]` exports, and `build.rs` fails the
build if a `.axle` file declares an `extern "C" fn` without a matching Rust shim.

## Known limitations

1. Lambda-driven `Optional.map` and the Stream API require lambdas.
2. `Reader` and `Writer` have no trait; `InputStream` and `OutputStream` do, declared in `axle/io/io.axle` over `Closeable`.
3. An enum payload may be a scalar, a payload-free `enum`, a `string` or an owning object — each freed once by the
   tag-keyed teardown. What is refused is a **payload-bearing** enum (releasing it would need a nested tag dispatch),
   a static `T[N]`, a tuple, and a vector.
4. `class Instant` / `class Duration` / `ZonedDateTime` are not provided; the free-function form covers the basics.
5. The `InetAddress` factories (`getByName`, `getLocalHost`) are exposed non-throwing, answering a handle-0 sentinel
   on failure.
6. Constructor inheritance is not wired: an empty subclass inherits the field layout, but one that needs a constructor
   declares its own, forwards to the base with `super(message)` as the **first** statement, then sets its own fields.
   A constructor never assigns an inherited field directly.
7. `sysinfo::totalMemory` / `availableMemory` raise `UnsupportedOperationException` (no platform-agnostic syscall path
    without a sysinfo crate dependency).

## See also

- `crates/5-stdlib/axle_stdlib/axle/` — the `.axle` surface (source of truth)
- `crates/7-dev/axle_doc/` — generates the site's reference pages from that surface
- `crates/4-runtime/axle_runtime/` — pre-loaded `Object` / `Exception` / `Closeable`

## License

Part of the Axle Runtime Library: `AGPL-3.0-only WITH AdditionRef-Axle-Runtime-Exception`. A program the Axle compiler builds
may be released under any license; see
[`LICENSE-RUNTIME-EXCEPTION`](../../../LICENSE-RUNTIME-EXCEPTION).
