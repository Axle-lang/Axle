# stdlib — `std/*` modules

**What it is.** The index of the `std/*` modules, one page per group. **Why it matters.** A module's group says where its name is documented and whether it needs a Rust native. **How to use it.** Find the group, then open its page.

54 `.axle` modules under `crates/5-stdlib/axle_stdlib/axle/` (48 thematic + 6 FFI-binding modules under `ffi/`), backed by Rust shims under `crates/5-stdlib/axle_stdlib/native/` for the modules that need one — see [when a module needs a Rust native at all](#when-a-module-needs-a-rust-native-at-all), which is a narrower set than "the ones that touch the OS". A module with no native pair compiles to bitcode like user code.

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

A user writes `use std::text::regex`; the compiler resolves it through
the metadata blob, and the call lands either in the module's bitcode or in
the `__axle_stdlib_<stem>_*` symbol of its native pair.

## When a module needs a Rust native at all

**Crossing the OS boundary is not the answer.** The line does not fall at "the
OS-boundary modules", because `@target(os = …)` puts the platform split inside
the language. A `.axle` declaration gated on a target is *removed before any
name is registered*, so it is never typechecked against the other target's
world and may bind that platform's own syscall directly
([`../overview/ports.md`](../overview/ports.md)). Two gated `extern "C"`
declarations and one Axle body above them express what would otherwise be a
pair of `#[cfg]` blocks.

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

**And the choice has a link-time consequence, which is why it is not taste.** A
native compiles into `axle_stdlib`'s **object**; an `.axle` module compiles into
its **bitcode**. A staticlib fuses its codegen units into one object, so a single
`std` symbol undefined in that object makes the linker pull `std`'s whole
codegen unit — the panic hook, the DWARF backtrace reader, the symbol demangler
— into *every* compiled Axle program, whether or not the code is ever reached.
Moving a module to `.axle` does not route that edge somewhere better: the object
that carried it stops existing.

Native pairs at `crates/5-stdlib/axle_stdlib/native/<group>/<stem>.rs`. The FFI mangling keys on the trailing path segment alone, so the symbol shape is `__axle_stdlib_<stem>_*` and the group prefix is a user-facing organisation only — moving a module between groups moves no symbol, while renaming its **stem** renames every one of them and the native shims must follow in lock-step or the linker looks for symbols nobody emits.

## Short module paths

A nested module also answers to a flat short spelling — `use std::math;`
reaches `std/numeric/math`. The resolution is a **rule**, not a table of
pairs: `StdlibMetadata::canonical_module_path` answers a written path that
names no module by the one module whose *last segment* matches it under the
same root. A rule has no gap for a new module to fall into; a written-out
table ships every new module with no short spelling until someone remembers
to add a line, and nothing says one is missing.

The rule answers the input unchanged in three cases, each of which fails as
the unresolved name it is (E0014) rather than resolving to a guess:

- the written path already names a module,
- nothing matches,
- **more than one** module shares the stem — an ambiguous short spelling
  resolves to nothing rather than to whichever came first.

A candidate *below* the written path is not a match either: `a/b` and a module
`a/b/b` share the stem `b`, and answering the child would turn a namespace into
one of its own members. The stdlib build collapses that shape before it gets
here (`axle/lang/lang.axle` is the module `std/lang`), so the case is a guard
rather than a bug.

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
- `ffi/{panic,path,file,env,args}.axle` — `axle_rt_*` runtime shims, one module per theme
  (panic reporter, path metadata / cwd / exe-path, file open, environment, command line; see [`../runtime/README.md`](../runtime/README.md)).

Three watchdogs hold the layering: `axle_internal_lint` `single-libc-binding` (one
`@link(symbol = …)` binding per libc/libm symbol, under `ffi/`),
`check_no_raw_ptr_outside_unsafe.sh` (every `as ptr` cast in `.axle`
sources sits in an `unsafe { … }` block), and
`check_facade_delegates.sh` (a static façade class — `Random`, `Float`, `Char`
— never re-declares an `extern "C" fn` its module already exposes as a free
fn; it delegates, so one FFI symbol keeps one Axle-side contract).

## The surface convention

Every stdlib surface answers one question — *who is the subject?* — asked as
three in order: an operation about **one value** is a method on it, one with
**state between two calls** is a class with a constructor, and one that is
neither is a **free function of a module**. A class with no field is none of
the three and is not written.

The rule, its prelude gate, and the cases that argue (`Random` / `Async`,
`Float` / `Char`, `ProcessBuilder` / `Process`) are stated once in
[`surface-convention.md`](surface-convention.md).

## Conventions

- `new Foo()` direct — no `xxxNew` factory.
- A class earns its place by holding state ([`surface-convention.md`](surface-convention.md)); an OS-boundary one holds it as a single `handle : i64` field (the root `Object` in `runtime/lang`, a layout marker, is the only `i32` case), which `axle_internal_lint` `vestigial-handle` requires a constructor or a method to populate. An explicit `constructor(...)` is required **only** when the ctor takes parameters; sema synthesises an implicit zero-arg ctor when none is declared (the `new Foo()` call then routes to the native `_new` directly). Exception classes carry zero fields.
- Throwing ABI: `(args..., err : *mut AxleException) -> T` with direct return. `err` is kept for binary compat but ignored — exceptions flow through `AxleException::raise`.
- Naming: `handle` (not `inner`/`placeholder`); `max` (not `maximum`); `removeAt(index)` on lists, `remove(arg)` on sets/maps; `from(s)` for string factories (`of` is reserved).

## Sema-level enforcement

- `throw X(...)` requires `X` to descend from `Exception` (E0001 with hint when not). Bare classes are rejected.
- Every thrown or propagated exception — the `RuntimeException` family included — requires an enclosing `!` error-set declaration or a `catch` (E0005), and a stdlib `.axle` source is held to the same rule as a program.
- `resolve_type` lazy-synthesises stdlib classes referenced by `Named { name }` in a `!` error set / `catch` / `:` supertype clause — no `use` needed for exception types.
- A native that may park its caller's task is declared `@wait(parks)` — a word only a stdlib module may write, refused (E0011) in a program. The build carries the fact to every consumer on `HirFunctionExport::wait`, for a wrapper that reaches such a native too, so an `async fn` calling one is E0767.
- A method that hands its own receiver back — a fluent setter, the `ProcessBuilder` chain, `StringBuilder.append` — is an Axle body ending in `return self`, never a native returning the receiver. The build solves the body (`HirFunction::result_alias`) and exports the position on `HirFunctionExport::returned_argument`, so a consumer that receives the method bodiless reads its result as a second name for the receiver rather than a fresh value it releases a second time. A native's Rust body is unread, so a native result is fresh; a handle class edits itself through a `void` native the body calls (`ProcessBuilder.__addArg`).
- A native whose body can arm an exception class its `.axle` declaration does not name fails the build (the `native_raise` module of `build.rs`), because a `catch` on the declared class would not take it. The class set is resolved over the whole native crate, so a raise reached through a sibling module's helper counts, and a raise whose class the scan cannot read is refused rather than assumed absent. A shim that arms nothing needs no `!`.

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

`axle/prelude.toml` is the single source of truth. The prelude is the
*language vocabulary*, not the library: what earns a place in it is a name
unambiguous in every program *and* called often enough for the qualifier to
be a real cost ([`surface-convention.md`](surface-convention.md#the-prelude-gate)).
Collections, I/O streams, net, concurrent primitives, regex, time, the boxing
facades, and `Pair` / `Optional` / `Path` are library and need an explicit
`use std::<module>::<Name>;`.

Four sections, plus one vocabulary that is not in the file at all:

- **The bare print vocabulary** — `print`, `println`, `eprint`, `eprintln` —
  is declared on the builtin, not in `prelude.toml`:
  `BuiltinSpec::bare_prelude` in `axle_hir::tables::builtins`, read by
  `resolve_callable`. The decision lives beside the builtin it describes.
  Every other builtin (`abs`, `hash_key`, `compare`, …) is reachable only
  through a builtin class's method dispatch, never as a free-standing call —
  those are exactly the common-word names that would collide with an ordinary
  user identifier. See [`../runtime/console.md`](../runtime/console.md).
- `[free_functions]` — bare names callable without `use`: `exit`, `sleep`,
  `now`, `nanoTime` (`std/sys`) and `argc`, `hasEnv`, `pid`, `parentPid`
  (`std/sys/process`). Only primitive-typed natives are auto-imported; the
  string-returning helpers (`osName` / `osArch` / `*Separator`, `cwd` /
  `getEnv` / …) stay behind a `use` until the `AxleString` return ABI is
  unified with Axle's `string == i8*` representation. The math / random / time
  / text free fns are **not** auto-imported — `pow`, `round`, `floor`, `seed`,
  `sin` are names a user program is entitled to define
  (`tests/samples/problems/arithmetic/integer_pow.axle` redefines `pow`), so
  they are reached through the receiver (`x.pow(e)`) or the module path
  (`use std::numeric::math;` → `math::pi()`).
- `[types]` — bare-name resolvable types: `Console` (`runtime/console`),
  `String` (`std/text`), and the exception hierarchy (`Object` and the
  throwable root `Exception` from `runtime/lang`, the rest from `std/lang`).
  `Pair` / `Optional` / `Array` / `ArrayList` / `HashMap` / `HashSet` / `Path`
  are library types and need an explicit `use`; `Future` is the built-in
  handle-type wrapper (`spawn` mints `Future<T>`, and so does an `async fn`
  call) needing no `use`.
- `[builtin_classes]` — auto-synthesised, with `Class.method(args)` routed to
  a `__`-prefixed dispatch id when one exists and to the regular handle FFI
  when it does not. Seven entries, each earning its place under the surface
  convention:

  | Entry | Module | Why a class |
  |---|---|---|
  | `Random` | | carries a stream |
  | `Async` | | carries a stream |
  | `ProcessBuilder` | | carries a pid and live stdio handles |
  | `Process` | | carries a pid and live stdio handles |
  | `Float` | `std/text/boxing` | holds only what has no receiver: the producers `Float::parse` and the `f32` special constants |
  | `Char` | `std/text/boxing` | holds only what has no receiver: the producers `Char::fromI32` / `parse` and the `char` bounds |
  | `Console` | `runtime/console` | the one entry the convention does not justify; it stays for the reason in [`../runtime/console.md`](../runtime/console.md) |

  - Every value operation of an `f32` or a `char` is a method on the value
    (`x.sqrt()`, `c.toI32()`), the primitive-receiver gate having admitted
    both.
  - A fieldless namespace class (`Math`, `System`, `I32`, `I64`, `F64`,
    `Bool`) has no entry here and no file anywhere: each such member is a
    method on the value it is about, or a free function of its module.
- `[internal]` — compiler-lowered fns (prefix `__`): `__string_concat`
  (`std/text`), `__array_index_get` / `__array_index_set`
  (`std/collections`). The `spawn` / `await` lowering is built into sema, not
  a prelude entry.

## How metadata + bitcode are linked in

`axle_stdlib/build.rs` compiles every `axle/**.axle` module with the in-tree compiler (build-time dogfood), embeds the resulting bitcode into the crate as `STDLIB_BITCODE`, and bincode-serialises the per-class metadata into `STDLIB_METADATA`. Both blobs are surfaced as `pub const` byte slices.

**The blobs are compiled for the crate's target, not for the machine running the build script.** A build script runs on the host, and the release's Windows compiler is cross-built on Linux, so the host is the wrong answer. `TargetFacts::of_cargo_build_env()` in `axle_common::target` reads cargo's `CARGO_CFG_TARGET_OS` / `CARGO_CFG_TARGET_ARCH` through `Platform::from_rust_target_os` / `Arch::from_rust_target_arch` — the mapping behind `Platform::host()`, so the blob's target is the one the compiler embedding it calls its host — and the build script hands it to both sema (`AnalyzeOptions::target`, which decides every `@target(…)` arm) and `Compiler::with_target` (triple and data layout). An unset variable, or an OS or architecture the compiler has no port of, is a typed `CargoTargetError` that fails the build, never a fallback to the host. `axle_runtime/build.rs` calls the same function for `runtime.bc`, so the two blobs cannot disagree on how a target is read. A blob compiled for the build host carries that host's triple into every fold (LLVM's "Linking two modules of different target triples" warning) and that host's `@target` selection into every program. `check_platform_cross.sh` reads the triple back out of each blob it cross-builds.

`axle_cli::pipeline` deserialises `STDLIB_METADATA` (+ `RUNTIME_METADATA`) **once per process** behind a `OnceLock` — through `StdlibMetadata::decode_checked`, which verifies each blob's `schema_version` against `CURRENT_SCHEMA_VERSION` (a stale or corrupt embedded blob is a typed `MetaDecodeError`, surfaced as the "binary is corrupt, reinstall" case rather than a raw bincode panic) — and feeds the merged class table to `AnalyzeOptions::with_stdlib`. `axle_codegen::Compiler::link_with_stdlib` links the user bitcode against `STDLIB_BITCODE` before `lld` runs.

The blob is bincode — positional and not self-describing — so a shape change is not read short, it is read *wrong*. One entry per bump of `CURRENT_SCHEMA_VERSION`, naming what moved and what the mis-decode would have cost, lives in [`crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md`](../../../crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md); read it before bumping, and add an entry when you do.

The public reference the docs site under `web/` renders is generated by the `axle_doc` binary into the site's generated reference directory — web/apps/docs/src/content/reference/, one JSON per module plus `index.json`, produced by `pnpm gen` (`gen:reference`). That directory is gitignored build output, so it is named here in prose rather than as a repository path: on a clean checkout it does not exist. That crate walks the same `crates/5-stdlib/axle_stdlib/axle/` tree and extracts doc-comments via `axle_lexer`. The markdown under `docs/public/stdlib/reference/` is gitignored generated output and is not what the site reads.

### The staleness guard

Both blobs enter a driver at **link** time, so `cargo build -p axle_stdlib` refreshes them without relinking the `axle.exe` already in `target/`: that binary keeps compiling against the stdlib as it was before the edit. `decode_checked` cannot see this — the schema is unchanged and the blob is well-formed; only the *facts* are old. A method whose `!` throws list grew is compiled as if it threw nothing, so sema raises no E0005 and codegen emits no post-call poll, and the exception is silently swallowed.

`build_modules/fingerprint.rs` closes that window. It is compiled into **both** `build.rs` and `axle_stdlib_drift`, so producer and consumer share one digest algorithm by construction:

- `build.rs` hashes every input under `fingerprint::SOURCE_ROOTS` (`axle/`, `native/`, `build.rs`, `build_modules/`) and stamps the digest into the crate as `STDLIB_SOURCE_FINGERPRINT`, alongside the tree it read from (`STDLIB_SOURCE_DIR`). The stamp resolves when `src/lib.rs` compiles — the same moment the blobs are `include_bytes!`'d — so digest and blobs are always one snapshot.
- `axle_stdlib_drift::source_drift()` re-hashes that tree at run time. `axle_cli::stdlib_guard::ensure_fresh_stdlib` calls it once at startup, for the commands that read stdlib contracts (`build` / `run` / `check` / `bench` / `profile` / `ports`; `new` and `fmt` never load metadata), and refuses to compile against a binary whose embedded stdlib has diverged from the source tree. `axle-mcp` reports the same answer from its health tools, and `axle-lsp` shows it to the editor once at `initialized` (`stdlib::stale_stdlib_warning`) — a server has no command to refuse, but hover and diagnostics would otherwise answer from contracts the stdlib source does not have.

**The consumer is its own crate, and that is the point.** `axle_stdlib` is built `crate-type = ["staticlib", "rlib"]`, and the staticlib is linked into every program the compiler produces. Re-hashing a tree walks a directory — `read_dir`, `metadata`, `Path::join` — and those name `std` entry points; an archive's object is taken all or nothing, so one of them in `axle_stdlib`'s own object drags `std`'s unit, the panic hook and the DWARF backtrace reader into a `fn main() { return 0; }`. A cargo feature would not have closed it either: features unify across a build graph, so any command that also built `axle_cli` would switch the walk back on for the archive, with nothing going red. `axle_stdlib` keeps the two `env!` strings, which carry no code.

The digest is **content**-addressed, never mtime-addressed: a `git checkout` or a `touch` rewrites mtimes without changing a byte, and an mtime comparison would reject a binary that is in fact correct. Every failure to read the tree degrades to `SourceDrift::Unavailable` (the installed-compiler case, where the sources were never there), so the guard can report staleness but never invent it. Since it runs before every build of a checkout, the files are read on a few threads at once and folded afterwards in sorted order, eight bytes per FNV step: the digest depends on the bytes alone, never on which thread read them.

`SOURCE_ROOTS` is also what `build.rs` feeds to `cargo:rerun-if-changed=`, so cargo's rebuild trigger and the guard's watch set are one declaration and cannot drift apart.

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
