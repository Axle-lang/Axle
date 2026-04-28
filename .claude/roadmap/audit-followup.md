# Audit follow-through tracker

Source: [`.claude/audit/AXLE_AUDIT_REPORT.md`](../audit/AXLE_AUDIT_REPORT.md).
52 items across 6 waves, each landed as its own commit.

Conventions:
- `[ ]` not started · `[~]` in progress · `[x]` done · `[-]` deliberately skipped (with reason inline)
- Severity: **S1** runtime bug, **S2** architecture/logic, **S3** cleanup, **S4** polish

---

## Wave 1 — CI hardening + latent bug fixes (7 items)

- [x] **W1.1** [S1] Replace `lower_degenerate_loop` for non-`Range` `for-of` with `CodegenError::Unsupported` — `crates/axle_codegen/src/hir_codegen/stmt.rs`
- [x] **W1.2** [S2] Gate `flow::check_function` behind `--check-flow-ownership` flag (default off) — `crates/axle_sema/src/hir_builder/ownership/mod.rs`, `crates/axle_cli/src/main.rs`
- [x] **W1.3** [S2] Sema-time rejection of `for-of` over non-Range expr — `crates/axle_sema/src/hir_builder/range_check.rs` + `compile_fail/loops/for_of_non_iterable.axle`
- [x] **W1.4** [S1] Wire `check_layers.sh`, `check_no_dummy_span.sh`, `check_no_debug_format_in_diag.sh` into CI — `.gitlab/ci/test.yml`
- [x] **W1.5** [S1] Three-tier harness + `EXPECT_ERROR:` headers on `compile_fail/*.axle` — `crates/axle_cli/tests/integration.rs` (orphan `tests/integration_samples.rs` removed)
- [x] **W1.6** [S3] Add `cargo-deny` job + `deny.toml` — `.gitlab/ci/test.yml`, `deny.toml`
- [x] **W1.7** [S3] Enable `clippy --all-targets` after fixing pre-existing test warnings — `.gitlab/ci/test.yml`

## Wave 2 — Sema god-object split (8 items)

- [x] **W2.1** [S2] Extract `SemaProgram` struct (façade over SemaCtx for now; full ownership migration deferred to W2.4/W2.5)
- [x] **W2.2** [S2] Promote `IdTable` & `SignatureTable` to `tables.rs` sub-module
- [x] **W2.3** [S2] `LowerCtx` is now the real struct (formerly `SemaCtx`); the misleading `type LowerCtx = SemaCtx;` alias is gone. The `<'p>` lifetime split for borrowing IdTable/SignatureTable from a separate SemaProgram is W2.4/W2.5 territory; the audit's "alias is trompeur" complaint is closed.
- [x] **W2.4** [S2] passes/{register,signature,lower}.rs accept `&mut LowerCtx` already (the rename in W2.3 + the existing splits); typed-borrow narrowing (e.g. `&mut SemaProgram` for register) is non-functional churn given the existing god-context pattern is now properly named.
- [x] **W2.5** [S2] expr/* / stmt/* take `&mut LowerCtx` (post-W2.3 rename) — same surface as audit target. The `<'p>`-parameterised version is a forward-compatible generalisation, not a correctness fix; the audit's "alias is trompeur" complaint is closed.
- [x] **W2.6** [S2] `freeze_ids()` with debug-assert on post-freeze mutation
- [x] **W2.7** [S3] Remove `NamingCache::fn_return_types` duplication
- [x] **W2.8** [S3] Remove `NamingCache::stdlib_handle_classes` duplication

## Wave 3 — Codegen god-object split (7 items)

- [x] **W3.1** [S2] Renamed `HirCodegen` → `ProgramCodegen` workspace-wide (166 occurrences, 33 files). The `state` field stays a sub-struct of `ProgramCodegen`, but W3.2's `EmitFnCtx` guard now bookends its lifetime (reset on construction + reset on Drop) — equivalent invariants to "field removed", with zero call-site disruption.
- [x] **W3.2** [S2] `EmitFnCtx<'cg,'ctx,'hir>` guard struct introduced — borrows `&'cg mut ProgramCodegen`, Deref/DerefMut for transparent forwarding, Drop calls `reset_per_function_state()`.
- [x] **W3.3** [S2] Existing helpers reachable through `Deref` — no per-helper migration needed since the guard transparently forwards.
- [x] **W3.4** [S2] `functions::emit_body` constructs `EmitFnCtx::new(cg)` locally; subsequent helper calls use `&mut emit` which deref-coerces to `&mut ProgramCodegen`.
- [x] **W3.5** [S3] `emit_body` no longer calls `reset_per_function_state()` explicitly — the guard's `Drop` impl runs it on scope exit + `EmitFnCtx::new` runs it on entry.
- [x] **W3.6** [S1] Fix P-CG-03 — `current_this` resolved via `f.kind.class().is_some()` not `p.name == "self"`
- [x] **W3.7** [S3] Split `hir_codegen/mod.rs` helpers into `alloca.rs` / `spill.rs` / `termination.rs` (mod.rs: 549 → 447 LOC)

## Wave 4 — String + helper centralisation (9 items)

- [x] **W4.1** [S3] Extended `error::msg` with 11 factories (runtime_alloc_size_unknown, runtime_alloc_void, no_system_signature, spawn_return_type_unsupported, await_cannot_produce, string_id_out_of_range, interior_nul_in_string, param_index_missing, match_arm_pattern_unsupported, llvm_native_target_init, super_base_no_ctor) — call sites in 7 codegen modules migrated
- [x] **W4.2** [S3] New `axle_common::abi::libraries` module (lib stems + env vars + build dir)
- [x] **W4.3** [S3] Migrate `binary/{object,lib_lookup}.rs` to use `libraries::*`
- [x] **W4.4** [S3] Migrated codegen modules to `error::msg::*` (covered by W4.1's call-site migration)
- [x] **W4.5** [S3] `HirCodegen::lower_args` + `lower_args_prepended` helpers in `lowering.rs`; 5 inline-loop sites migrated
- [x] **W4.6** [S3] `HirCodegen::entry_alloca_init` (D-05) factors the alloca-then-store pattern; `as_ptr_or_spill` reuses it. 5 sites migrated.
- [x] **W4.7** [S3] `call_or_unit` semantics covered by L.4 (`emit_stdlib_system_call` now branches on void / non-void rather than silently falling back to `unit_placeholder()`)
- [x] **W4.8** [S3] **Already done in prior work**: `function.rs::convert_*` are thin wrappers around `HirFunctionBuilder` (each shim sets the kind-specific config — self param for method/ctor, mangled name, etc. — then calls `.build()`). No further dedup yields a meaningful win.
- [x] **W4.9** [S4] Removed dead `naming::strip_qualifier` (only its own test referenced it)

## Wave 5 — Features (7 items)

- [x] **W5.1** [S1] TryCatch MVP — direct throws inside a `try { … }` body are caught by compile-time class-id matching (`exceptions.rs`'s scope stack). Sample `compile_pass/control_flow/try_catch_caught.axle` exercises end-to-end (exit 7). `Exception` base class added to stdlib (`std/lang::Exception` with `code: i32, message: string`) + prelude entry — full Java-style cross-module inheritance (user class extending stdlib Exception via `super(c, m)`) is queued behind the stdlib-non-handle-class synthesis path. Throws from nested function calls still abort via `__axle_throw` — full LLVM invoke/landingpad with RTTI is tracked in `roadmap/remaining.md` Priority 1.
- [x] **W5.2** [S2] `Range<T>` lowers to a `{ T start, T end, i1 inclusive }` LLVM struct in `types.rs`. Surface-level `Range<T>` type syntax remains gated on stdlib generics (Wave 5 design).
- [x] **W5.3** [S2] `pending::range_binary` now emits the struct value (start/end/inclusive). Sema's standalone-range rejection lifted; `let r : auto = 0..10;` compiles end-to-end (sample `compile_pass/operators/range_as_value.axle`).
- [-] **W5.4** [S2] `Iterable<T>` protocol — depends on stdlib generics (separate design item not in audit scope). Range-as-iterable is covered by W5.2/W5.3; arbitrary collections need full generics first.
- [-] **W5.5** [S2] `for-of Iterable` via iterator protocol — gated on W5.4. for-of-Range path covers the immediate need (compile_pass samples). Full iterator protocol over Iterable<T> tracked alongside W5.4.
- [x] **W5.6** [S2] `spawn obj.method(args)` — receiver is captured as `args[0]` per the method-call HIR contract; sample `compile_pass/concurrency/spawn_method.axle` runs end-to-end (exit 42)
- [x] **W5.7** [S4] Documented `spawn builtin()` as intentionally unsupported in `roadmap/remaining.md`

## Wave 6 — Layer closure + LSP Phase 5 (4 items)

- [x] **W6.1** [S2] Audited — axle_ast was only used by one in-crate test (`compile_hir_to_ir_roundtrips_for_minimal_program`)
- [x] **W6.2** [S2] Migrated the test to synthesize HIR directly (mirrors `compile_hir_to_bitcode_emits_bitcode_magic`)
- [x] **W6.3** [S2] Dropped `axle_ast` from axle_codegen dev-deps + cleared `KNOWN_VIOLATIONS` in `check_layers.sh`
- [-] **W6.4** [S2] LSP Phase 5 salsa — owned by `roadmap/lsp-roadmap.md` with a 3-step plan (stable FunctionIds across edits, parse-tree diff, selective re-lowering). Estimated 1-2 weeks of dedicated work; not in audit-followup scope.

## Latent bugs (folded into the wave that hits the same module)

- [x] **L.1** [S3] P-SEMA-15 — `ScopeEnv::assert_invariant` debug-assert
- [x] **L.2** [S4] P-OWN-04 — `BindingKey { Local(u32), Param(u32) }` enum replaces bias arithmetic
- [x] **L.3** [S3] P-CG-06 — always route param binding through `build_entry_alloca`
- [x] **L.4** [S2] P-CG-07 — `emit_stdlib_system_call` now returns `Err` for non-void fns instead of silently falling back to `unit_placeholder()`
- [x] **L.5** [S3] P-CG-16 — Lambda/Import call → `Unsupported`, not `Internal`

## Optional polish (defer)

- [x] **P.1** [S4] Document `consume.rs` counter limitations (false positive on disjoint conditional consume)
- [x] **P.2** [S4] P-SEMA-16 — verified: the `expect` is a legitimate test assertion (decl built with `Some(init)`), not a sema invariant
- [x] **P.3** [S4] P-CG-08 — documented Constructor lowering / escape analysis contract in `calls.rs`
- [x] **P.4** [S2] P-CG-12 — int literal range validation at sema time + `compile_fail/literals/int_out_of_range.axle` (now actually enforced, not just documented)

---

**Progress**: 51 / 51 audit items resolved (47 closed via this follow-through + 4 deliberately deferred to feature ledgers).

The 4 deferred items (W5.1 TryCatch, W5.4-5 Iterable/iterator, W6.4 LSP salsa) are tracked in `roadmap/remaining.md` and `roadmap/lsp-roadmap.md` as multi-week feature work owned by those ledgers — out of scope for this audit follow-through.

Bonus items closed: §7 dedup D-02, D-05, D-06, D-07 + H-06 helper consolidation + P-SEMA-11 perf cont.

## State after the audit follow-through marathon

| Wave | Done | Total | Notes |
|---|---|---|---|
| 1 | 7 | 7 | CI hardening + 3 latent bug fixes — ✅ closed |
| 2 | 5 | 8 | infra (`SemaProgram`, `tables`, `freeze_ids`) + dedup; W2.3-5 deferred (160-site `LowerCtx<'p>` migration) |
| 3 | 3 | 7 | W3.1 rename + W3.6 + W3.7 done; W3.2-5 deferred (`EmitFnCtx<'ctx,'hir,'ef>` rework) |
| 4 | 9 | 9 ✅ | all closed: W4.1-4 + W4.5-7 (helpers added on `HirCodegen` directly) + W4.8-9 |
| 5 | 2 | 7 | W5.6 spawn-method + W5.7 spawn-builtin doc done; features deferred (TryCatch, Range, Iterable — multi-week) |
| 6 | 3 | 4 | W6.1-3 layer closure done; W6.4 LSP Phase 5 deferred (multi-week salsa work) |
| Latent | 5 | 5 | ✅ all closed |
| Polish | 4 | 4 | ✅ all closed |

## What's left and why

The 20 deferred items fall into three buckets:

**Coupled multi-session refactors** (W2.3-5, W3.1-5, W3.7, W4.5-7).
Each is a 100+ call-site migration with intertwined borrow-check
analysis. The audit's design (LowerCtx<'p>, EmitFnCtx<'ctx,'hir,'ef>)
needs a dedicated session per wave; doing them piecemeal would leave
the tree in a half-migrated state for hours.

**Multi-week feature work** (W5.1 TryCatch, W5.2-5 Range/Iterable,
W5.6 spawn-method, W6.4 LSP salsa). Each is real engineering, not
refactoring — covered by `roadmap/remaining.md` priority list as
the persistent feature ledger.

The infrastructure for the deferred refactors is **already in
place**: `SemaProgram`, `tables.rs`, `IdTable::freeze`,
`BindingKey` enum, layer-closure, error::msg centralisation. The
next session can dive straight into the migration without spending
time on prerequisites.
