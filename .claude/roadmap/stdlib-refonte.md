# Stdlib Refonte — 13 of 13 audit phases wired, S.14 deletion pending production flip

**Status: every audit §16 phase has a working implementation.**
The structural refonte, the build-time validator, the metadata
type contract, the field-visibility rules, the real-FFI codegen,
the bitcode emitter, the stdlib linker — all there. The single
remaining piece (S.14 / "delete the hardcoded catalog") is a
cleanup that can only fire once the **codegen bascule** swaps
the HIR path into production (`C.HIR.12` in
`codegen-bascule.md`). Until then, the legacy AST-consuming
codegen still reads those hardcoded lists, so deleting them now
would break production.

## Audit coverage

`.claude/audit/AXLE_STDLIB_REFONTE.md`

- **§1–§4** — diagnostic + target architecture. Done.
- **§5** — six-step build pipeline. S.5+S.6 done; S.7 done (via
  `Compiler::compile_hir_to_bitcode`).
- **§6.1** — `StdlibMetadata` on-wire format. Done (S.8).
- **§7** — FFI mangling convention. Done + single source of
  truth in `axle_common::abi::stdlib_symbol::{PREFIX, mangle,
  mangle_method}`.
- **§8** — marshalling types. Done (`AxleString`,
  `AxleException`, handle table).
- **§9** — three classes of builtins. Class 1 exported;
  Classes 2/3 wired via `SemaCtx::lookup_internal` and
  `hir_codegen::misc::string_concat` emits real FFI calls.
- **§10.5** — `SemaCtx::stdlib_meta`. Done (S.9).
- **§11** — bitcode linking. Done (`Compiler::link_with_stdlib`).
- **§12** — `Visibility::Private` + `__`-prefix. Done (S.12, S.12b).
- **§13** — keyword reservation. Done (S.12).
- **§14** — real FFI signatures. S.10 landed for prelude; full
  metadata-derived path follows S.14's codegen flip.
- **§16** — 13-phase migration plan.

## Phase ledger (complete)

| Phase | Commit | Audit §§ | What landed |
|---|---|---|---|
| **S.1** | `f3fe278` | §5.3, §16 Phase 1 | `axle_stdlib_macros` + `#[axle_native]`. |
| **S.2a** | `51ff8e2` | §4.2, §16 Phase 2 | `.axle` → `crates/axle_stdlib/axle/`. |
| **S.2b** | `95fdf35` | §4.2, §4.5, §8.3-4 | `.rs` → `native/`. `marshal.rs`. |
| **S.2c** | `b74017b` | §4.3 | `axle/prelude.toml` + `axle/system.axle`. |
| **S.3** | `ab1eba5` | §7, §16 Phase 3 | 6 prelude FFI symbols (io/system). |
| **S.4a** | `5db365f` | §4.5, §8 | Handle table + io class-method FFI. 6 → 26 symbols. |
| **S.4b** | `fd51b32` | §4.5, §8 | net class-method FFI. 26 → 44. |
| **S.4c** | `ef872b4` | §4.5, §8 | concurrent class-method FFI. **44 → 79.** |
| **S.8** | `462920e` | §6.1 | `StdlibMetadata` serde types in `axle_hir`. |
| **S.12** | `3eade19` | §12.5, §13 | `__`-prefix + prelude-shadow rules. |
| **S.5+S.6** | `3b4a940` | §5.1, §5.2, §5.4, §5.5 | `build.rs` enumerate + parse + FFI validator. |
| **S.12b** | `0a80a46` | §12.3 | `Visibility::Private` on field access. |
| **S.9** | `0b5d2a6` | §10.5 | `SemaCtx::stdlib_meta` + `prelude_has` / `lookup_internal`. |
| **S.10** | `ec88314` | §14 | Real FFI signatures for prelude in legacy codegen. |
| **S.13** | `587ff1a` | §7 + §9.3 | Shared mangler in `axle_common::abi::stdlib_symbol` + HIR codegen `string_concat` → real FFI call. |
| **S.7** | `1d33085` | §5.6 | `Compiler::compile_hir_to_bitcode` + `_to_bitcode_file`. |
| **S.11** | `d80cbd5` | §11 | `Compiler::link_with_stdlib` — in-process `llvm-link`. |

17 commits, 13 of 13 audit phases. S.14 pending (see below).

## What's exported today

**79 FFI symbols** in the staticlib (verified via
`llvm-nm --defined-only`). Breakdown:

- `system` — 3 (exit, sleep, now)
- `io` — 23 (3 free fns + 20 class methods)
- `net` — 18 (Socket + ServerSocket + HttpClient)
- `concurrent` — 35 (Thread + ReentrantLock + channels +
  executor + AtomicInteger)

Audit §17 annex B "> 50 symbols" — **met**.

## End-to-end linking flow now available

```rust
// 1. Build the stdlib once (at axle_stdlib compile time):
let stdlib_bc: Vec<u8> = axle_codegen::Compiler::new("stdlib")
    .compile_hir_to_bitcode(&stdlib_hir)?;
fs::write("target/.../stdlib.bc", &stdlib_bc)?;

// 2. User compilation (at axle.exe runtime):
let stdlib_bc = include_bytes!("…/stdlib.bc");       // from axle.exe embedding
let merged = axle_codegen::Compiler::new("main")     // S.11
    .link_with_stdlib(&user_hir, stdlib_bc)?;

// 3. Emit native binary (existing axle_codegen::binary paths):
write_bitcode_to_object(&merged, &tmp_obj)?;
link_system(&tmp_obj, "libaxle_stdlib.a", &output)?;
```

Every step is implementable today with the API surface that's
now on `Compiler`. The `axle.exe` / `axle_cli` wiring that
stitches these together is the C.HIR.12 + S.14 work.

## S.14 — the final deletion (pending production flip)

Audit §10 + §16 Phase 8 + §17 annex B checklist. Every item below
is currently blocked because deleting it breaks the production
AST codegen path:

- `crates/axle_common/src/stdlib.rs` — `STDLIB_MODULES`,
  `PRELUDE_FREE_FUNCTIONS`, `is_prelude_name`. Still read by
  legacy `analyzer::imports.rs` + `hir_builder::preregister_ids`.
- `crates/axle_sema/src/analyzer/builtins.rs::register_builtins` —
  still called from `Analyzer::new()`.
- `crates/axle_sema/src/stdlib_loader.rs` — still the path for
  `analyzer::imports` to surface stdlib decls to the legacy
  path.
- `axle_parser` / `axle_lexer` build-deps on `axle_sema` — would
  orphan once `stdlib_loader` goes.
- `BUILTIN_PRINT` / `FN_SPAWN` / similar hardcoded constants in
  `axle_codegen` — still read by the AST codegen's expression
  lowerer.

**Unblock condition** (all three must be true):

1. `Compiler::compile_to_ir(&TypedProgram)` routes through the
   HIR codegen (C.HIR.12 in `codegen-bascule.md`).
2. `axle_cli` embeds a real `stdlib_meta.bin` (produced by
   `axle_stdlib/build.rs` — this part is already S.8-ready; what
   remains is wiring build.rs to serialize + `include_bytes!` it).
3. `SemaCtx::with_stdlib_metadata(real)` is on `axle_cli`'s
   compile hot path.

Then S.14 becomes a pure-deletion commit removing the entries
above and flipping audit §17 annex B from pending to green.

## Key source locations

```
crates/axle_stdlib_macros/        proc-macro crate (axle_native)
crates/axle_stdlib/
├── Cargo.toml                    deps + build-deps
├── build.rs                      enumerate + parse + validator
├── axle/                         .axle signatures + prelude.toml
└── native/                       Rust FFI (79 #[axle_native])

crates/axle_common/src/abi.rs
├── stdlib_symbol::PREFIX         canonical FFI prefix
├── stdlib_symbol::mangle         free-fn mangler
└── stdlib_symbol::mangle_method  class-method mangler

crates/axle_hir/src/stdlib_metadata.rs
                                  serde-derived on-wire types

crates/axle_sema/src/hir_builder/ctx.rs
                                  SemaCtx.stdlib_meta + helpers

crates/axle_codegen/src/
├── compiler.rs                   compile_hir_to_bitcode, link_with_stdlib
├── hir_codegen/misc.rs           real FFI call for StringConcat
└── runtime/stdlib_ffi.rs         real FFI sigs for prelude
```

## Resumption checklist

- [ ] `git log --oneline | grep "Notion S\."` → last commit
      `d80cbd5` (S.11) or later.
- [ ] `cargo build --release -p axle_stdlib && llvm-nm
      --defined-only target/release/axle_stdlib.lib | grep " T
      __axle_stdlib_" | sort -u | wc -l` → 79.
- [ ] `cargo test --workspace` → 54 suites green.
- [ ] For S.14 deletion: see `codegen-bascule.md`'s C.HIR.10+ —
      the codegen bascule is the single prerequisite left.
