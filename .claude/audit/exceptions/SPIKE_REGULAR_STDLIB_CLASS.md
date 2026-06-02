# Spike — pure-Axle (regular/heap) stdlib classes

> Investigation only (no implementation). Assesses what it takes to let a
> stdlib `.axle` module define a class with a real constructor + compiled
> method bodies (e.g. a pure-Axle `StringBuilder`/`File`), instead of the
> current native handle class. Unblocks E8/E9/E10 of the consolidation ticket.
> Backed by file:line reads of sema/codegen/build + an empirical E8 attempt.

## Problem recap (roadmap §3.7)

`synthesize.rs:130` forces every field-bearing stdlib class to a **native
handle class** (`new` → native `__axle_stdlib_<stem>_<Class>_new`, type =
`i64`). A pure-Axle `StringBuilder` compiles but fails to **link**
(`undefined __axle_stdlib_text_StringBuilder_new`) because the user side
still emits the handle-factory call while the pure-Axle bitcode exports a
regular ctor symbol instead.

## How stdlib bodies reach user programs (key fact)

The stdlib build (`axle_stdlib/build.rs`) compiles every `.axle` module —
**including non-native class method/ctor bodies** — into `stdlib.bc`
(`axle_stdlib::STDLIB_BITCODE`), mangling names via `rewrite_stdlib_names`
→ `mangle_method` (`__axle_stdlib_<stem>_<Class>_<method>`). The user
pipeline LLVM-links `stdlib.bc` into the user module
(`codegen::bitcode_link::link_with_stdlib`). The metadata (`stdlib_meta.bin`,
`CURRENT_SCHEMA_VERSION = 3`) is **signature-only** (no bodies) — it carries
fields, `ctor_params`, method names, and **`is_native` per method**.

So a body-bearing stdlib class's ctor+methods already exist as compiled
symbols in `stdlib.bc`. The only gap is the **user-side synthesis** binding
`new`/methods to those symbols via the struct-class path, not the handle path.

## The three current class shapes

| | type (LLVM) | `new` | methods | ctor |
|---|---|---|---|---|
| **Native handle** | `i64` | `stdlib_handle_new` → calls `_new` factory | native FFI symbols | native `_new` stub |
| **Exception heap** | struct ptr | `lower_alloc` (struct) | native FFI | synthesized body (`this.message=message`) |
| **User class** | struct ptr | `lower_alloc` | compiled-in-user-module | real body, `Class::__ctor` |
| **Regular stdlib (target)** | struct ptr | `lower_alloc` | **extern mangled (stdlib.bc)** | **extern mangled `::__ctor` (stdlib.bc)** |

The target shape = exception-heap's struct-ptr machinery, but with the ctor
and methods linked from `stdlib.bc` (extern mangled symbols) rather than a
synthesized body / Rust native.

## What actually needs to change (bounded)

1. **Discriminator** — `synthesize.rs:130`. A field-bearing stdlib class whose
   methods are **non-native** (`HirFunctionExport.is_native == false` → bodies
   live in `stdlib.bc`) is a *regular heap class* → **skip
   `add_stdlib_handle_class`** (→ struct-ptr type automatically via
   `types.rs:126`). Discriminator data already in metadata; **no schema bump**.
2. **External constructor** — the one genuinely new piece. Register a ctor
   `HirFunction` with `kind = Constructor{class, self_param}`, **extern** (no
   body, resolves to the `stdlib.bc` ctor symbol), placed in
   `indices.constructors` so `lower_alloc::invoke_ctor` (codegen
   `alloc/heap.rs:212`) calls it with the struct-ptr `self` prepended — instead
   of `register_synthetic_ctor` (the `_new` handle stub) or
   `register_exception_ctor` (synthesized body).
3. **Methods — NO change.** `synthesise_native_fn` already emits an extern decl
   with the exact mangled symbol `__axle_stdlib_<stem>_<Class>_<method>`, which
   `stdlib.bc` defines. The user side doesn't care whether the symbol is backed
   by Rust or Axle bitcode — same call ABI.
4. **Type / alloc / dispatch — NO change.** Not-a-handle ⇒ struct ptr,
   `lower_alloc`, `resolve_method_with_id` all fire automatically.
5. **build.rs ctor mangling — likely a small fix.** `rewrite_stdlib_names`
   (`build.rs:313`) splits on `'.'` for methods and has a `<...>::__ctor`
   branch for *generic* instances, but a **non-generic** regular-class ctor is
   named `Class::__ctor` (`naming::ctor_of`, `::` separator). Confirm/fix that
   it mangles to a clean `__axle_stdlib_<stem>_<Class>___ctor` (no stray `::`)
   so the user-side extern ctor symbol matches `stdlib.bc`.

## Risks (ranked)

- **R1 — field-layout agreement (highest).** `stdlib.bc`'s ctor/methods access
  fields by offsets fixed at build time; the user-side struct layout is lowered
  from metadata fields. They must be byte-identical (order, padding). Both
  derive from the same field list deterministically — likely fine, but a
  mismatch is silent memory corruption. Verify via the build+run oracle.
- **R2 — ctor symbol spelling.** See change #5; `::__ctor` non-generic path
  must produce a valid matching symbol on both sides.
- **R3 — `self` ABI on method calls.** Method calls must prepend the struct ptr
  matching `stdlib.bc`'s `self` param. The exception-heap ctor already proves
  struct-ptr `self` works; confirm for instance-method calls.
- **R4 — teardown / leak.** A raw `i64`/`ptr` buffer field is not freed by
  `synth_dtor` (only `T[]`/`HeapShared`). StringBuilder/IO buffers leak unless
  an explicit `dispose()`/`close()` is called — same as the native handle today.
  Acceptable for MVP; not a double-free risk.
- **R5 — generics (out of scope here).** Generic regular-heap stdlib classes
  (collections: `ArrayList<T>`, `HashMap<K,V>`) add monomorphization to the
  ctor/method mangling. **StringBuilder and the IO classes (File, streams,
  buffered, scanner, path) are non-generic** → in scope; collections deferred.

## Effort & recommendation

**Effort:** non-generic regular-heap stdlib class = **MEDIUM, bounded** — a
focused sema change (discriminator in `synthesize.rs` + external-ctor
registration in `register.rs`) + a small `build.rs` ctor-mangling check, then
verification. Roughly 1–2 focused days to land + prove on `StringBuilder`
(build+run oracle on the existing SB samples). Once it works, E9/E10 IO classes
reuse the same path; **generic collections stay deferred** (R5).

**Soundness:** materially lower than first feared — it reuses the existing
struct-class machinery (exceptions/user classes), not new memory model. The one
real hazard is R1 (layout agreement), mitigated by deterministic lowering +
runtime verification.

**Recommendation:** feasible and worth a focused implementation pass for
`StringBuilder` first (smallest non-generic proof). If it lands green
(compile + Linux build+run of `stringbuilder*.axle`), proceed to E9/E10 IO
classes on the same mechanism. If R1/R2 prove thornier than expected during
implementation, fall back to keeping IO native and close on E11 consolidation.

## Key files

- `crates/axle_sema/src/hir_builder/stdlib_class/{synthesize.rs:130, register.rs}` — discriminator + ctor registration
- `crates/axle_codegen/src/hir_codegen/alloc/heap.rs:{46,107,212,282}` — handle vs struct alloc + invoke_ctor
- `crates/axle_codegen/src/hir_codegen/types.rs:126` — handle→i64 vs struct ptr
- `crates/axle_stdlib/build.rs:{274,313}` — `rewrite_stdlib_names` ctor/method mangling
- `crates/axle_common/src/abi/stdlib_symbol.rs:{41,52}` — `mangle`/`mangle_method`
- `crates/axle_hir/src/stdlib_metadata/types.rs` — `HirClassExport`, `HirFunctionExport.is_native`
- `crates/axle_sema/src/hir_builder/synth_dtor.rs:36` — field cleanup (R4)
