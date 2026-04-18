# Stdlib Refonte — 9 of 13 phases done, 4 blocked on codegen bascule

**Status: every phase reachable without the codegen bascule is
landed.** The four remaining phases (S.7, S.10, S.11, S.13) all
depend on `axle_codegen`'s bitcode emission + runtime linking,
which in turn wait on the HIR codegen bascule completing (see
[`codegen-bascule.md`](codegen-bascule.md) § "C.HIR.10+"). The
stdlib's structural half is finished: sources split, FFI
symbols exported, build-time validator watching, metadata type
contract defined and consumed by sema.

## Audit reference

`.claude/audit/AXLE_STDLIB_REFONTE.md`

- **§1–§4** — diagnostic + target architecture. Done.
- **§5** — six-step build pipeline. Phases 1-5 done; phase 6
  (compile non-native to bitcode) is S.7, blocked.
- **§6.1** — `StdlibMetadata` on-wire format. Done (S.8).
- **§7** — FFI mangling convention. Done.
- **§8** — marshalling types. Done (`AxleString`,
  `AxleException`, handle table).
- **§9** — three classes of builtins. Class 1 (prelude free fns)
  exported; Classes 2 + 3 partially wired through
  `SemaCtx::lookup_internal`, full codegen substitution is S.13.
- **§10.5** — `SemaCtx::stdlib_meta`. Done (S.9, inline fallback
  until S.7 produces a real blob).
- **§11** — bitcode linking. S.11, blocked.
- **§12** — `Visibility::Private` + `__`-prefix. Done (S.12, S.12b).
- **§13** — keyword reservation. Done (S.12).
- **§14** — real FFI signatures in codegen. S.10, blocked.
- **§16** — 13-phase migration plan.

## Phase ledger (full)

| Phase | Commit | Audit §§ | What landed |
|---|---|---|---|
| **S.1** | `f3fe278` | §5.3, §16 Phase 1 | `axle_stdlib_macros` crate + `#[axle_native]` attribute. |
| **S.2a** | `51ff8e2` | §4.2, §16 Phase 2 | `.axle` → `crates/axle_stdlib/axle/`. |
| **S.2b** | `95fdf35` | §4.2, §4.5, §8.3-4 | `.rs` → `native/`. `marshal.rs` (AxleString, AxleException). |
| **S.2c** | `b74017b` | §4.3 | `axle/prelude.toml` + `axle/system.axle`. |
| **S.3** | `ab1eba5` | §7, §16 Phase 3 | 6 prelude FFI symbols (io/system). |
| **S.4a** | `5db365f` | §4.5, §8 | Handle-table + io class-method FFI. **6 → 26 symbols.** |
| **S.4b** | `fd51b32` | §4.5, §8 | net class-method FFI. **26 → 44 symbols.** |
| **S.4c** | `ef872b4` | §4.5, §8 | concurrent class-method FFI. **44 → 79 symbols.** |
| **S.8** | `462920e` | §6.1 | `StdlibMetadata` serde types in `axle_hir`. |
| **S.12** | `3eade19` | §12.5, §13 | `__`-prefix + prelude-shadow rules. |
| **S.5+S.6** | `3b4a940` | §5.1, §5.2, §5.4, §5.5 | `build.rs` enumerate + parse + FFI coherence validator. |
| **S.12b** | `0a80a46` | §12.3 | `Visibility::Private` on field access. |
| **S.9** | `0b5d2a6` | §10.5 | `SemaCtx::stdlib_meta` + `prelude_has` / `lookup_internal` + inline fallback. |

13 commits, 9 of 13 audit phases.

## What's exported today

**79 FFI symbols** in the staticlib (verified via
`llvm-nm --defined-only`). Breakdown:

- `system` — 3 (exit, sleep, now)
- `io` — 23 (3 free fns + 20 class methods across File / BufferedReader / BufferedWriter / PrintWriter)
- `net` — 18 (Socket + ServerSocket + HttpClient)
- `concurrent` — 35 (Thread + ReentrantLock + UnboundedChannel + BoundedChannel + ThreadPoolExecutor + AtomicInteger)

Audit §17 annex B "> 50 symbols" — **met**.

## Build pipeline status

`cargo build -p axle_stdlib` runs `build.rs` which:

1. Enumerates `axle/*.axle` → pairs with `native/*.rs`.
2. Lexes + parses every `.axle`.
3. Scans `native/*.rs` via `syn` for `#[axle_native]` symbols.
4. Cross-checks: every `native fn` in the `.axle` must have a
   matching Rust symbol under the `__axle_stdlib_…` name.

Failures today surface as `cargo:warning=…` (not hard errors).
Known-broken:

- `axle/collections.axle` — pre-existing parse issues with
  generics + exception-handling syntax the current parser
  doesn't fully support. Documented in the build log.

Switching warnings → errors is the final orchestration step
(§5.7) that lands alongside S.7 completion.

## Remaining phases — all codegen-blocked

### S.7 — Compile non-native Axle fns to bitcode (audit §5.6)

**Blocked on codegen bascule.** Needs
`axle_codegen::Compiler::compile_stdlib_module(hir) -> bytes`
that emits LLVM bitcode instead of an IR string. The HIR codegen
(`hir_codegen`) is currently at C.HIR.9 scaffolding (60%) and
doesn't yet have runtime linking. Once C.HIR.10+ lands, S.7
becomes a thin wrapper: write the non-native Axle fns' bitcode
to `target/.../stdlib.bc`, serialize `StdlibMetadata` to
`stdlib_meta.bin`, done.

### S.10 — Real FFI signatures in codegen (audit §14)

**Blocked on codegen bascule.** The legacy AST codegen still
declares every stdlib extern as `(ptr, ptr) -> ptr`. The HIR
codegen already emits real signatures (via its own
`HirCallTarget::Function` path) — but production compiles still
go through the AST codegen. Completing C.HIR.12 (production flip
to HIR) is the gate.

### S.11 — Link bitcode + staticlib (audit §11)

**Blocked on codegen bascule.** Needs
`axle_cli::pipeline::run_llvm_link(main.bc, stdlib.bc)` + the
system linker invocation consuming `libaxle_stdlib.a`. C.HIR.11
is the precursor; S.11 follows it.

### S.13 — Classes 2 + 3 lowering (audit §9.2 / §9.3)

**Partially wired.** `SemaCtx::lookup_internal(InternalRole)` now
returns the FFI symbol for `SpawnTask` / `AwaitFuture` /
`StringConcat` / etc. What's missing is the **consumer side**:

- sema's `HirExprKind::StringConcat` variant should lower to
  `HirExprKind::Call { target: HirCallTarget::Function(id_of(__string_concat)), … }`
  instead of keeping the dedicated variant.
- codegen's HIR StringConcat placeholder should emit a real
  call to the FFI symbol returned by `lookup_internal`.

Both of those need the **HIR codegen's runtime-linking path**
(C.HIR.10) because without a live `libaxle_stdlib.a` symbol
table, `Call` of a resolved FFI is the same opaque placeholder
the current `StringConcat` lowering is.

### S.14 — Delete the hardcoded catalog (audit §10 / §16 Phase 8)

**Blocked on S.13 + codegen bascule.** Specific deletions:

- `crates/axle_common/src/stdlib.rs` — removed once
  `SemaCtx::with_stdlib_metadata(real)` is on the CLI hot path.
- `crates/axle_sema/src/analyzer/builtins.rs` — removed once
  the prelude injection via `SemaCtx::stdlib_meta` produces the
  same symbols the legacy `register_builtins` does.
- `crates/axle_sema/src/stdlib_loader.rs` — removed once sema
  stops reading `.axle` at user compile time.
- `BUILTIN_*` / `FN_*` constants in `axle_codegen` — removed
  with C.HIR.12.

All of these have the same blocker: the HIR codegen must be the
production path first.

## Key source locations

```
crates/axle_stdlib_macros/        proc-macro crate (axle_native)
crates/axle_stdlib/
├── Cargo.toml                    deps + build-deps on lexer/parser/ast/syn
├── build.rs                      enumerate + parse + FFI validator
├── axle/                         .axle signatures + prelude.toml
└── native/                       Rust FFI (79 #[axle_native] exports)

crates/axle_hir/src/stdlib_metadata.rs
                                  serde-derived on-wire types

crates/axle_sema/src/hir_builder/ctx.rs
                                  SemaCtx.stdlib_meta + lookup_internal
                                  fallback_stdlib_metadata() shim
```

## Resumption checklist

- [ ] `git log --oneline | grep "Notion S\."` → last commit
      `0b5d2a6` (S.9) or later.
- [ ] `cargo build --release -p axle_stdlib && llvm-nm
      --defined-only target/release/axle_stdlib.lib | grep " T
      __axle_stdlib_" | sort -u | wc -l` → 79.
- [ ] `cargo test --workspace` → 54 suites green.
- [ ] If continuing stdlib work: the four remaining phases all
      require codegen bascule progress first. Move to
      `codegen-bascule.md` and push C.HIR.10 onwards.
- [ ] If the codegen bascule unblocks: S.7 → S.13 → S.10 →
      S.11 → S.14 in that order.

## Dependency graph (final)

```
            S.1-S.3 (structural)
                 │
                 ▼
         S.4 (class FFI, 79 symbols)
                 │
                 ▼
         S.5+S.6 (build.rs validator)
                 │
                 ├─────► S.8 (metadata types) ─► S.9 (SemaCtx consumes)
                 │                                         │
                 ▼                                         ▼
         S.12 + S.12b (visibility rules)           DONE HERE.
                                            ──────────────────────
                                            │  REMAINING BLOCKED  │
                                            │   ON CODEGEN:       │
                                            │    S.7  S.10  S.11  │
                                            │    S.13  S.14       │
                                            └─────────────────────┘
```
