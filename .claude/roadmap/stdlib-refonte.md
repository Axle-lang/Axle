# Stdlib Refonte — Phases 1-4, 8, 12 done

**Status: 6 of 13 audit phases landed, 79 FFI symbols in the
staticlib, type-level metadata contract defined.** The stdlib is
now a full FFI citizen — every class method from io / net /
concurrent has a real `extern "C"` entry point, the handle-table
infrastructure routes Axle `i32` handles to real Rust resources,
and `StdlibMetadata` exists as the serializable payload the build
pipeline (S.5/S.6) will produce and sema (S.9) will consume. What
the audit calls "no user program compiles realistically" is
resolved from the symbol side. What remains is the build
pipeline, metadata consumption, and the parts blocked on the
codegen bascule.

## Audit reference

`.claude/audit/AXLE_STDLIB_REFONTE.md`

- **§1** — diagnostic of the pre-refonte state. Read once then
  archive.
- **§2** — six guiding principles. P1 ("stdlib is a compiled
  artefact embedded in `axle.exe`") and P5 ("zero catalog
  hardcoding") drive the design.
- **§4.2** — target directory layout. Done.
- **§5** — six-step build pipeline. **Not started.**
- **§6.1** — StdlibMetadata on-wire format. Type contract done in
  S.8; emitters / readers still pending.
- **§7** — FFI mangling convention. Mechanically applied in
  S.3/S.4.
- **§8** — marshalling types. `AxleString` / `AxleException` done
  in S.2b; handle table in S.4a.
- **§9** — three classes of builtins. Class 1 (prelude free
  functions) exported; Classes 2 and 3 still hardcoded in
  sema/codegen.
- **§12** — `Visibility::Private` + `__`-prefix rules. S.12
  partial — `__`-prefix rejected in user code, prelude
  shadowing rejected; full `Visibility::Private` on field access
  still pending (needs `current_module` slot on SemaCtx).
- **§13** — keyword reservation. Done in S.12.
- **§16** — 13-phase migration plan.

## Phase ledger

Each row = one `git log --oneline | grep "Notion S\."` commit.

| Phase | Commit | What landed |
|---|---|---|
| **S.1** | `f3fe278` | New crate `axle_stdlib_macros` with `#[axle_native]` attribute macro → `#[no_mangle] pub extern "C"`. |
| **S.2a** | `51ff8e2` | `.axle` sources moved to `crates/axle_stdlib/axle/`. Sema loader path updated. |
| **S.2b** | `95fdf35` | Rust FFI moved to `crates/axle_stdlib/native/`. New `marshal.rs` with `AxleString` + `AxleException`. `src/lib.rs` re-export shim. |
| **S.2c** | `b74017b` | `axle/prelude.toml` + `axle/system.axle`. Declarative only. |
| **S.3** | `ab1eba5` | 6 prelude FFI exports: `io_print/_println/___string_concat`, `system_exit/_sleep/_now`. |
| **S.4a** | `5db365f` | Handle-table infrastructure + io class-method FFI (File / BufferedReader / BufferedWriter / PrintWriter). **6 → 26 symbols.** |
| **S.4b** | `fd51b32` | net class-method FFI (Socket / ServerSocket / HttpClient). **26 → 44 symbols.** |
| **S.4c** | `ef872b4` | concurrent class-method FFI (Thread / ReentrantLock / Unbounded & BoundedChannel / ThreadPoolExecutor / AtomicInteger). **44 → 79 symbols.** |
| **S.8** | `462920e` | `StdlibMetadata` types in `axle_hir::stdlib_metadata` — `HirFunctionExport` / `HirClassExport` / `HirTypeRef` / `PreludeSpec` / `QualifiedName` / `InternalRole` / `Visibility`. All serde-derived, bincode round-trips verified. |
| **S.12** | `3eade19` | `PRELUDE_FREE_FUNCTIONS` + `is_prelude_name` in `axle_common::stdlib`. `SemaCtx.is_stdlib_module` flag. `identifier::check` refuses `__`-prefix in user code. `preregister_ids` refuses top-level `fn <prelude_name>`. |

## Key source locations

```
crates/axle_stdlib_macros/        proc-macro crate (axle_native)
├── Cargo.toml                    proc-macro = true
├── src/lib.rs                    single attribute macro
└── tests/expansion.rs            2 integration tests

crates/axle_stdlib/
├── Cargo.toml                    deps on axle_stdlib_macros, parking_lot
├── axle/                         .axle signatures
│   ├── prelude.toml              declarative prelude (§4.3)
│   ├── io.axle, collections.axle, concurrent.axle, net.axle
│   └── system.axle               exit/sleep/now
├── native/                       Rust FFI
│   ├── mod.rs
│   ├── marshal.rs                AxleString + AxleException (§8)
│   ├── handles.rs                RwLock<HashMap<i32, Arc<dyn Any>>>
│   ├── system.rs                 3 #[axle_native]
│   ├── io.rs                     23 #[axle_native] (3 free + 20 class methods)
│   ├── net.rs                    18 #[axle_native] (Socket + ServerSocket + HttpClient)
│   ├── concurrent.rs             35 #[axle_native] (6 classes)
│   ├── collections.rs            not yet FFI-exported (no `native fn` in collections.axle)
│   └── errors.rs                 Rust helper types
└── src/lib.rs                    re-export shim

crates/axle_hir/src/
└── stdlib_metadata.rs            serde-derived types for stdlib_meta.bin

crates/axle_common/src/
└── stdlib.rs                     STDLIB_MODULES + PRELUDE_FREE_FUNCTIONS
                                  + is_prelude_name helper (temporary hardcoded
                                    fallback until S.9 consumes real metadata)
```

## What's exported today

**79 FFI symbols** (up from 0 before the refonte). Verified:

```bash
cargo build --release -p axle_stdlib
llvm-nm --defined-only target/release/axle_stdlib.lib | grep " T __axle_stdlib_" | sort -u | wc -l
# → 79
```

Per-module breakdown:

- `__axle_stdlib_system_*` — 3 (exit, sleep, now)
- `__axle_stdlib_io_*` — 23 (3 free + 20 class methods across 4 classes)
- `__axle_stdlib_net_*` — 18 (Socket, ServerSocket, HttpClient)
- `__axle_stdlib_concurrent_*` — 35 (Thread, ReentrantLock, UnboundedChannel, BoundedChannel, ThreadPoolExecutor, AtomicInteger)

Audit §17 annex B check "> 50 symbols" — **met** (79).

## What's next

### S.5 — Build pipeline enumerate + typecheck (audit §5.1 / §5.2)

Create `crates/axle_stdlib/build.rs`. `enumerate_stdlib_modules`
walks `axle/` and pairs each `.axle` with its `native/*.rs`.
`parse_and_typecheck_module` invokes `axle_lexer::tokenize` →
`axle_parser::parse` → `axle_sema::analyze`, fails the cargo
build on any error. Needs build-dependencies on lexer / parser /
ast / sema / common. One mid-sized commit.

### S.6 — Axle ↔ Rust coherence validator (audit §5.3 / §5.4 / §5.5)

The real "shift-left validation" phase. `build.rs` parses each
`native/*.rs` with `syn`, extracts `#[axle_native]` function
signatures, compares against the `native fn` declarations in the
matching `.axle` file. Misnames, missing impls, wrong arities
become actionable cargo build errors with the copyable stub
layout from §5.5.

### S.7 — Compile non-native Axle functions to bitcode (audit §5.6)

**Blocked on codegen bascule.** Needs `axle_codegen::Compiler`
to emit bitcode from HIR (currently at C.HIR.9, still emitting
IR text; real bitcode emission lands with the HIR codegen's
runtime linking phases).

### S.9 — SemaCtx consumes StdlibMetadata (audit §10.5)

Wire the `StdlibMetadata` contract from S.8 into `SemaCtx`. On
`SemaCtx::new`, take an `Option<&StdlibMetadata>` argument; if
present, call `inject_prelude` that populates the scope / type
tables from it. This is the point where `register_builtins` and
the legacy `STDLIB_CACHE` in `axle_sema::analyzer::imports` can
start retiring.

Implementation notes:
- Until the build pipeline produces a real `stdlib_meta.bin`,
  `SemaCtx::new` can build an inline `StdlibMetadata` at runtime
  from the existing hardcoded fallback (`PRELUDE_FREE_FUNCTIONS`
  + the stdlib loader output). Same behaviour, HIR-metadata-
  shaped API.
- Error propagation: prelude lookup misses become
  `E0001`-category diagnostics instead of panics (audit §10.5
  explicitly accepts `panic!` for "corruption of embedded
  metadata", but until everything is embedded, lookup misses
  are normal).

### S.10 — Real FFI signatures in codegen (audit §14)

**Blocked on codegen bascule.** The AST-based codegen still has
`declare_stdlib_imports` emitting `(ptr, ptr) -> ptr`. The HIR
codegen at C.HIR.5a already emits `HirCallTarget::Function` /
`Builtin` / `Method` with real signatures — the bascule to
using HIR as the sole codegen driver (C.HIR.12) has to complete
before this phase can delete the AST shim.

### S.11 — Link bitcode + staticlib (audit §11)

**Blocked on codegen bascule** (specifically S.7 and C.HIR.11).
Needs `axle_codegen` to produce `.bc` files + `axle_cli` to
orchestrate `llvm-link` + the system linker.

### S.12b — Visibility::Private on field accesses

Partial S.12 landed here; full enforcement needs a
`current_module: String` slot on SemaCtx and a field-access
visitor in `hir_builder::expr::access` / `expr::lvalue`. Single
commit once the module-tracking slot exists.

### S.13 — Classes 2 + 3 lowering (audit §9.2 / §9.3)

**Depends on S.9** — once sema has a live `StdlibMetadata`, the
hardcoded `emit_spawn` / `emit_string_concat` in codegen can
switch to
`ctx.stdlib_meta.internal_functions[InternalRole::StringConcat]`
lookups.

### S.14 — Delete the hardcoded catalog (audit §10 / §16 Phase 8)

Depends on S.9. Remove:

- `crates/axle_common/src/stdlib.rs` — the hardcoded lists.
- `crates/axle_sema/src/analyzer/builtins.rs` — `register_builtins`.
- `crates/axle_sema/src/stdlib_loader.rs` — the disk-based loader.
- `axle_parser` / `axle_lexer` deps from `axle_sema/Cargo.toml`.
- All `BUILTIN_PRINT` / `FN_SPAWN` constants in `axle_codegen`.

Audit §17 annex B is the final checklist.

## Dependency graph between S.x phases

```
S.1 ─┐
S.2 ─┼→ S.3 ─→ S.4 ─→ S.5 ─→ S.6 ─┬→ S.9 ─→ S.14
     │                           │
     │                           │
     │                           ▼
     │         S.7 (blocked) ─→ S.8 (done) ─→ S.13
     │             │                            ▲
     │             ▼                            │
     │         S.11 (blocked)                   │
     │                                          │
     ▼                                          │
  S.12 (S.12 done except Visibility::Private field-access check)

       S.10 (blocked — waits for codegen bascule C.HIR.12)
```

## Resumption checklist

When picking this back up:

- [ ] `git log --oneline | grep "Notion S\." | head` → last
      commit should be `3eade19` (S.12) or later.
- [ ] `cargo build --release -p axle_stdlib && llvm-nm
      --defined-only target/release/axle_stdlib.lib | grep " T
      __axle_stdlib_" | sort -u | wc -l` → 79 symbols.
- [ ] `cargo test --workspace` → 54 suites green.
- [ ] Pick the next reachable phase:
      - **S.5** (enumerate + typecheck) — straight continuation,
        no blockers.
      - **S.9** (SemaCtx metadata consumption) — also unblocked;
        bigger because it touches the analyzer startup.
      - **S.12b** (field-access visibility) — single commit,
        parallelisable.
      - **S.6** (coherence validator) — requires S.5.
      - Phases S.7 / S.10 / S.11 / S.13 remain gated on the
        codegen bascule.
