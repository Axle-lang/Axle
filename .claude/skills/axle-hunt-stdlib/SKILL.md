---
name: axle-hunt-stdlib
description: "Bug-hunt map of the standard library — the `.axle` surface in `axle_stdlib/axle/` (collections: ArrayList, HashMap, HashSet; io, net, text, numeric, time, sys, concurrent, ffi), its native Rust half (`native/*.rs` with `#[axle_native]`), the build pipeline that keeps the two in lock-step (`build.rs`, `build_modules/`, FFI mangling), the serialised metadata blob, and `axle_stdlib_macros` / `axle_stdlib_drift`. Where a container double-frees an element, a buffer's unwritten capacity is read, the surface and native halves diverge, or an edit is not seen because the CLI embeds the old bitcode. Use when auditing or changing a stdlib module."
---

# Hunting in the standard library

Part of `axle-guide-bug-hunt`. The stdlib is **Axle code compiled by the compiler it ships with**:
it exercises ownership, generics, unsafe and FFI harder than any user program, and its bugs ship to
every user. A stdlib bug is often a compiler bug in disguise — and the reverse.

## The region

- `axle_stdlib/axle/{collections, io, net, text, numeric, time, sys, concurrent, core, lang, ffi, system}` — pure-Axle modules, plus `std/ffi` direct bindings via `@link(symbol = …)` that bypass the mangling.
- `axle_stdlib/native/*.rs` — the Rust half, each export marked `#[axle_native]` (expands to `#[no_mangle] pub extern "C"` under the mangled name).
- `axle_stdlib/{build.rs, build_modules/}` — builds the metadata blob and bitcode; **panics on any FFI-mangling divergence** between the `.axle` surface and `native/`; `axle_common::abi::stdlib_symbol::{mangle, mangle_method}` is the single shape (`__axle_stdlib_<module>_<Class>_<method>`).
- `axle_stdlib_macros`, `axle_stdlib_drift` (does the baked artefact still describe the sources on disk), `axle_tls`.

## Read first

- @docs/internal/stdlib/README.md and @docs/internal/stdlib/surface-convention.md, then the module page (`collections.md`, `io.md`, `net.md`, `text.md`, `numeric.md`, `sys.md`, `time.md`, `core.md`, `concurrent.md`, `lang.md`).
- @docs/internal/sema/lowering/stdlib-generic-monomorphisation.md and `stdlib-class-synthesis.md` — how a generic stdlib class reaches a user program.
- @crates/5-stdlib/axle_stdlib_macros/README.md, @crates/6-tools/axle_stdlib_drift/README.md; `axle-guide-stdlib` for the change procedure.

## Relations worth knowing (discovered, not assumed)

- **Coherence is checked at build time, not by the macro**: the Rust-native ↔ `native fn` signature agreement lives in `build.rs`; a divergence is a build panic, not a runtime surprise — but only for what the scan sees. Names that bypass it (`@link(symbol)`) are checked by nobody; audit them by hand against `libc`/`libm`/runtime signatures (width, signedness, pointer-ness).
- **Generic bodies are compiled once, against a non-refcounted type parameter**, and re-attached per instantiation as `carried_body`; the ownership rewrites do not see inside. `ArrayList<T>`'s internals are safe because every element access is a value move or a compare; **the unchecked intrinsics (`getUnchecked`/`setUnchecked`) bypass element-ownership bookkeeping** and are safe only for refcount-neutral access.
- **Capacity versus length.** Collections allocate more slots than they write. The buffers start `new unzeroed T[n]` (written by `add` before being read; control bytes cleared right after the allocation); an owning element is zeroed by the compiler anyway. Any new read of a slot past `len`, or any `grow` that copies the wrong prefix, reads unwritten memory for a scalar type.
- **Sizes and positions are `i64`** across collections; a `u32`/`i32` narrowing in a native or a call site is a latent overflow.
- **The CLI embeds the stdlib bitcode and metadata at its own build time**: after a stdlib edit, rebuild `-p axle_cli`, not only `-p axle_stdlib`, or you see phantom "undefined symbol" / "declare-only" errors. `axle_stdlib_freshness` answers whether the baked artefact is stale.
- **Schema**: a serialised HIR field change needs the `CURRENT_SCHEMA_VERSION` bump and its `METADATA_VERSIONS.md` entry (`axle-hunt-hir`).

## How a bug is born here

- **Double free through a container**: the same `string` stored in two containers (`ArrayList<string>` and `HashMap<string, …>`), an `insert` that overwrites a value without releasing the old one, a `removeAt` whose duplicate slot is released twice, a sort that permutes owning slots with a plain copy.
- **A leak through a convenience**: `StringBuilder.toString()` returning an owned string every call in a hot loop; a getter returning a field that the caller then frees.
- **Quadratic or allocating "O(1)"**: `removeAt` is O(n) and allocates — never use it as a pop; hash probing with a wrapped mask or a mirror width that is not what the probe reads.
- **Unbounded input**: stream transfers, reads with a caller-supplied length, HTTP bodies, JSON nesting, DNS labels: each needs a bound and an error, not an allocation of whatever was asked.
- **Native half**: unchecked pointer/length pairs from Axle, `from_raw_parts` over a string header, a returned buffer the Axle side frees with the wrong routine, a panic crossing the `extern "C"` boundary.
- **Platform semantics**: path separators, `\r\n`, UTF-8 vs UTF-16 APIs, file handle ownership on error paths, `Closeable` release when the constructor throws.

## Census

- `Grep` `getUnchecked|setUnchecked|unsafe` in `axle/**`.
- `Grep` `new unzeroed` and then each read of a slot ≥ `len`.
- `Grep` `@link\(symbol` — the unchecked FFI surface.
- `Grep` `unsafe|from_raw_parts|as \*(const|mut)|unwrap\(\)|expect\(|panic!` in `native/`.
- `Grep` `as (i32|u32|u16|i16|u8)` on a size or position.
- `Grep` `toString\(\)|concat|StringBuilder` inside loops.

## Tests and tools

`axle_stdlib/tests/` (the FFI-symbol canary parses `native/*.rs` and checks the bitcode declares only mangled names); the samples under `tests/samples/{compile_pass,compile_fail}/stdlib/**` and the collections benchmarks; the compile-and-run corpus for double frees; `axle_own` for leaks; a container-of-owning-elements test per mutating method (add, set, remove, clear, grow, sort, rehash, destructor). Regenerate the public API reference when doc comments change (`axle-docs-public`).

## Reports

`.claude/audit/stdlib/STDLIB_<module>_<subject>_<date>.md` (`collections_arraylist`, `collections_hashmap`, `io`, `net`, `text`, `native_<file>`, `build_modules`).
