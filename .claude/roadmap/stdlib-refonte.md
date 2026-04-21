# Stdlib Refonte — S.1 through S.14 + S.RE.1–11 all DONE

**Status: end-to-end.** Every audit §16 phase has a working
implementation, every hardcoded duplicate has been deleted,
`axle_stdlib/build.rs` emits the full artefact triple (static
library + `stdlib.bc` merged LLVM bitcode + `stdlib_meta.bin`
bincode), `axle_cli` embeds the artefacts via `include_bytes!`,
and `axle_sema::analyze_with_stdlib` consumes the injected
metadata on the production hot path.

## Audit coverage

`.claude/audit/AXLE_STDLIB_REFONTE.md`

- **§1–§4** — diagnostic + target architecture. Done.
- **§5** — six-step build pipeline. Done (S.5+S.6 validator;
  S.7 bitcode emission; S.RE.5 merge + write).
- **§6.1** — `StdlibMetadata` on-wire format. Done (S.8).
- **§6.4** — embedding into axle.exe. Done (S.RE.10).
- **§7** — FFI mangling convention. Done + single source of
  truth in `axle_common::abi::stdlib_symbol::{PREFIX, mangle,
  mangle_method}`.
- **§8** — marshalling types. Done (`AxleString`,
  `AxleException`, handle table).
- **§9** — three classes of builtins. Class 1 exported;
  Classes 2/3 wired via `SemaCtx::lookup_internal` and
  `hir_codegen::misc::string_concat` emits real FFI calls.
- **§10** — delete hardcoded catalog. Done (S.14 + S.RE.11).
- **§10.5** — `SemaCtx::stdlib_meta`. Done (S.9 + S.RE.10).
- **§11** — bitcode linking. Done (`Compiler::link_with_stdlib`
  + `merge_bitcodes`).
- **§12** — `Visibility::Private` + `__`-prefix. Done (S.12, S.12b).
- **§13** — keyword reservation. Done (S.12).
- **§14** — real FFI signatures. Done (S.10 for prelude; S.RE.5
  for the full metadata; S.RE.7 for HIR codegen native-skip).
- **§16** — 13-phase migration plan. **All 13 phases landed.**

## Phase ledger (complete)

| Phase | Commit | Audit §§ | What landed |
|---|---|---|---|
| **S.1** | `f3fe278` | §5.3, §16 Phase 1 | `axle_stdlib_macros` + `#[axle_native]`. |
| **S.2a** | `51ff8e2` | §4.2, §16 Phase 2 | `.axle` → `crates/axle_stdlib/axle/`. |
| **S.2b** | `95fdf35` | §4.2, §4.5, §8.3-4 | `.rs` → `native/`. `marshal.rs`. |
| **S.2c** | `b74017b` | §4.3 | `axle/prelude.toml` + `axle/system.axle`. |
| **S.3** | `ab1eba5` | §7, §16 Phase 3 | 6 prelude FFI symbols (io/system). |
| **S.4a** | `5db365f` | §4.5, §8 | Handle table + io class-method FFI. 6 → 26. |
| **S.4b** | `fd51b32` | §4.5, §8 | net class-method FFI. 26 → 44. |
| **S.4c** | `ef872b4` | §4.5, §8 | concurrent class-method FFI. **44 → 79.** |
| **S.8** | `462920e` | §6.1 | `StdlibMetadata` serde types in `axle_hir`. |
| **S.12** | `3eade19` | §12.5, §13 | `__`-prefix + prelude-shadow rules. |
| **S.5+S.6** | `3b4a940` | §5.1, §5.2, §5.4, §5.5 | `build.rs` enumerate + parse + FFI validator. |
| **S.12b** | `0a80a46` | §12.3 | `Visibility::Private` on field access. |
| **S.9** | `0b5d2a6` | §10.5 | `SemaCtx::stdlib_meta` + helpers. |
| **S.10** | `ec88314` | §14 | Real FFI signatures for prelude in legacy codegen. |
| **S.13** | `587ff1a` | §7 + §9.3 | Shared mangler + HIR codegen `string_concat` → real FFI call. |
| **S.7** | `1d33085` | §5.6 | `Compiler::compile_hir_to_bitcode` + `_to_bitcode_file`. |
| **S.11** | `d80cbd5` | §11 | `Compiler::link_with_stdlib`. |
| **S.RE.1–4** | `8919248` | §2-P2, §5.5, §annexe B | Sema gate + fail-fast build + llvm-nm ≥50 test + collections.axle parse fix. |
| **S.RE.5** | `f5188fd` | §5.6 + §6 | Build-time emission of `stdlib.bc` + `stdlib_meta.bin` (merged bitcode + serialized metadata) into OUT_DIR. |
| **S.RE.6/7** | `54e8368` | §5.1 | Class-method HIR lowering (qualified names + self/Param(0) + native-skip in HIR codegen) + FFI-mangling post-pass. |
| **S.RE.8/9** | `932ac08` | §5.1 + §9.1 | concurrent.axle HIR attach (per-fn id reset + self-field fallback); collections.axle sema (class generic_params hoisted + null assignable). |
| **S.RE.10** | `9a06a0a` | §6.4 | `axle_cli::pipeline` embeds `stdlib.bc`/`stdlib_meta.bin` via `include_bytes!` + `axle_sema::analyze_with_stdlib` entry point. |
| **S.14 / S.RE.11** | `a57605e` | §10 + §16 Phase 8 | **Deletion**: `axle_common::stdlib`, `axle_sema::stdlib_loader`, `hir_builder::ctx::fallback_stdlib_metadata`, hardcoded `STDLIB_MODULES` in imports.rs. `prelude.toml` now sole source of truth; `build.rs` parses `[free_functions]/[types]/[internal]`; real param/return types populated via `hir_type_to_ref`. |

25 commits spanning S.1 through S.14 + 11 refonte-review tightens.

## What's exported today

**79 FFI symbols** in the staticlib (verified via
`llvm-nm --defined-only` and by `tests/ffi_symbols.rs`):

- `system` — 3 (exit, sleep, now)
- `io` — 23 (3 free fns + 20 class methods)
- `net` — 18 (Socket + ServerSocket + HttpClient)
- `concurrent` — 35 (Thread + ReentrantLock + channels +
  executor + AtomicInteger)

Audit §17 annex B "> 50 symbols" — **met**.

## End-to-end linking flow now implemented

```rust
// 1. Build the stdlib once (at axle_stdlib compile time, via build.rs):
//    $OUT_DIR/stdlib.bc        — merged LLVM bitcode (all 5 modules)
//    $OUT_DIR/stdlib_meta.bin  — bincode-serialized StdlibMetadata

// 2. axle.exe embeds them:
pub const STDLIB_BITCODE: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/stdlib.bc"));
pub const STDLIB_METADATA: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_meta.bin"));

// 3. User compilation (axle_cli::pipeline):
let meta: StdlibMetadata = bincode::deserialize(axle_stdlib::STDLIB_METADATA)?;
let typed = axle_sema::analyze_with_stdlib(&program, meta.clone())?;
let merged = Compiler::new("main")
    .link_with_stdlib(&user_hir, axle_stdlib::STDLIB_BITCODE)?;

// 4. Emit native binary (existing axle_codegen::binary paths).
```

Every step works today. What's NOT yet wired: the production
`Compiler::compile_to_ir` + `compile_to_binary` still take the
AST path — that's the C.HIR.12 flip in `codegen-bascule.md`.

## Tests guarding the pipeline

`crates/axle_stdlib/tests/ffi_symbols.rs`:
- `stdlib_exports_at_least_fifty_ffi_symbols` — counts
  `#[axle_native]` attrs across `native/*.rs` (≥ 50).
- `stdlib_exports_are_unique` — no duplicate ffi names.
- `stdlib_bc_declares_only_mangled_ffi_names` — parses
  `stdlib.bc` via inkwell, asserts every function starts with
  `__axle_stdlib_`.
- `stdlib_meta_deserializes_with_current_schema` — bincode
  roundtrip + schema-version check + required modules present.

`crates/axle_stdlib/tests/sema_probe.rs`,
`crates/axle_stdlib/tests/codegen_probe.rs` — diagnostic tests
(`#[ignore]`d) that walk every `.axle` through the full
lex→parse→sema→codegen chain and print the shape of each
module. Used to diagnose regressions.

## Key source locations

```
crates/axle_stdlib_macros/        proc-macro crate (axle_native)
crates/axle_stdlib/
├── Cargo.toml                    deps + build-deps
├── build.rs                      pipeline: enumerate + parse + sema
│                                          + HIR mangle-rename
│                                          + per-module bitcode
│                                          + merge_bitcodes
│                                          + write stdlib.bc +
│                                            stdlib_meta.bin
├── axle/                         .axle signatures + prelude.toml
├── native/                       Rust FFI (79 #[axle_native])
├── src/lib.rs                    STDLIB_BITCODE / STDLIB_METADATA
│                                 statics (include_bytes!)
└── tests/                        ffi_symbols + sema_probe +
                                  codegen_probe

crates/axle_common/src/abi.rs
├── stdlib_symbol::PREFIX         canonical FFI prefix
├── stdlib_symbol::mangle         free-fn mangler
└── stdlib_symbol::mangle_method  class-method mangler

crates/axle_hir/src/stdlib_metadata.rs
                                  serde-derived on-wire types

crates/axle_sema/src/hir_builder/ctx.rs
                                  SemaCtx.stdlib_meta (starts empty;
                                  callers inject via
                                  with_stdlib_metadata)

crates/axle_sema/src/lib.rs
                                  analyze_with_stdlib entry point

crates/axle_cli/src/pipeline.rs
                                  stdlib_metadata() OnceLock cache;
                                  calls analyze_with_stdlib

crates/axle_codegen/src/
├── compiler.rs                   compile_hir_to_bitcode,
│                                 link_with_stdlib, merge_bitcodes
├── hir_codegen/misc.rs           real FFI call for StringConcat
├── hir_codegen/mod.rs            skips emit_body when is_native
└── runtime/stdlib_ffi.rs         real FFI sigs for prelude
```

## Nothing pending on this track

The stdlib refonte audit is fully closed. Further work on the
stdlib itself (more functions, fuller Rust impls) happens in the
normal development flow — not as a migration phase.

The only stdlib-adjacent work still outstanding lives in
[`codegen-bascule.md`](codegen-bascule.md):

- **C.HIR.10a** — Builtin dispatch via runtime FFI (print,
  printf, malloc, free, exit). Today HIR codegen's
  `HirCallTarget::Builtin` emits an Internal error.
- **C.HIR.10b** — `HeapAlloc` invokes `Class::__ctor` (so
  `new File()` actually runs the constructor instead of just
  zero-init).
- **C.HIR.10d** — `Free` emits the FFI `free(ptr)` call.

These unblock user programs that exercise more than the
already-working primitives.
