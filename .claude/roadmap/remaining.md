# Remaining Work

Master index of what's left across the whole rearchitecture effort.

**Snapshot**: commit `a01953a`. 1005 tests pass, 0 fail, 6 pre-existing
ignored across 58 suites. All of Phases A/B/C/D/E.3/F.1/G.1-G.6.6/H.1/H.2/
H.4/H.5/H.6 MVP/I/R-07/R-08/R-10 + L.PRE.2/L.PRE.3 are closed.

See [`../../memory/audit_v4_progress.md`](../../memory/audit_v4_progress.md)
(tracked in auto-memory, updated every session) for the DONE ledger.

---

## Audit V4 open items

| Phase | Items | Status |
|-------|-------|--------|
| **E.1** HirFunctionBuilder | full builder | **TODO** — low ROI; direct functions already idiomatic after `begin_function` |
| **E.2/E.4** Builders | Call / Alloc / Loop | **TODO** — low ROI; same reasoning |
| **G.6.7** Simplify TypedProgram | drop `.program` field + AST clone | **BLOCKED** on axle_memory migration |
| **H.3** range_binary | InternalRole lowering | **DEFERRED** — needs stdlib `Range<T>` struct |
| **H.6 real** TryCatch | LLVM `invoke`/`landingpad`/`resume` | **TODO** — biggest single remaining feature |
| **R-01 / D-02** Sentinel diagnostics | 7 sites in `hir_builder/expr/` | **TODO** — medium-sized, well-scoped |
| **R-06** Dead HIR variants | ArenaAllocate / RefcountInc / RefcountDec | **OUTDATED** — all three ARE emitted; only R-06's assessment needs removing from audits |
| **R-09** TODO/FIXME cleanup | 72 comments | **TODO** — informational |
| **A.5** wildcard_enum_match_arm | 107 sites | **TODO** — one afternoon |

---

## Priority 1 — Real TryCatch with LLVM landing pads (H.6 full)

**Why**: the current MVP drops catch clauses; a throw unconditionally
aborts the program. Real `try { … } catch(T e) { … }` needs stack
unwinding that crosses call frames.

**Why not setjmp/longjmp**: investigated in commits `eb2416d / ca2fa71 /
4deeeeb`. Two walls:
1. Wrapping `setjmp` in a Rust/C function is UB — longjmp restores SP
   to a frame that has already returned.
2. Emitting `_setjmp` directly into LLVM IR on Windows MSVC needs SEH
   unwind metadata (`.xdata` / `.pdata`) that inkwell doesn't
   synthesise — causes `STATUS_ACCESS_VIOLATION` at the setjmp site.

**Correct path**: LLVM's native exception handling via
`invoke`/`landingpad`/`resume`. inkwell 0.5 exposes all three:
- `Builder::build_invoke(fn, args, normal_bb, catch_bb)`
- `Builder::build_landing_pad(exc_ty, personality, catch_types, is_cleanup, name)`
- `Builder::build_resume(val)`
- `FunctionValue::set_personality_function(personality_fn)`

**Shape**:

```text
define i32 @main() personality ptr @__axle_personality {
entry:
  %rv = invoke ptr @maythrow(i1 true)
          to label %try.body.cont unwind label %try.catch
try.body.cont:
  ; … body …
  br label %try.merge
try.catch:
  %lpad = landingpad { ptr, i32 }
            catch ptr @MyException_typeinfo
  %exc = extractvalue { ptr, i32 } %lpad, 0
  ; bind %exc to local, run catch body
  br label %try.merge
try.merge:
  ret i32 0
}
```

**Subtasks**:
1. Write `__axle_personality` in `axle_runtime::exception`. Follow
   Itanium ABI on Linux/macOS; on Windows MSVC, the same ABI works via
   LLVM's `WinEH` if we mark the function appropriately.
2. Add a `HirCodegen` side-table that, when building an expression
   inside a try scope, picks the landing-pad BB as its unwind target.
3. Replace every `build_call` inside a try scope with `build_invoke`
   routing to that landing pad (all direct calls, constructor calls,
   method calls).
4. Lower `HirTryCatchStmt` to: landing-pad BB + typeinfo comparison
   chain (one block per catch clause) + unreachable rethrow tail.
5. RTTI: a minimal class-name global per class (`<ClassName>_typeinfo`)
   plus runtime `strcmp` dispatch. Raffinable later with proper
   Itanium typeinfo tables.

**Scope**: 1–2 weeks. Ship behind a feature flag until the happy-path
sample `try_catch_basic.axle` runs AND throws/catches correctly.

---

## Priority 2 — Memory pass migration + G.6.7 (TypedProgram simplification)

**Why**: `axle_memory::SafetyAnalyzer::analyze` still walks
`typed.program.declarations` (AST). To drop `TypedProgram.program` and
the `program.clone()` in `analyze_inner` (R-03 + G.6.7), the memory
pass must consume `HirProgram` instead.

**Files to port** (~2000 lines):

```
crates/axle_memory/src/
├── cfg/builder.rs     CFG built from FunctionDecl → HirFunction
├── cfg/traversal.rs
├── cfg/mod.rs
└── analysis/
    ├── auto_defer.rs
    ├── bounds_checking.rs
    ├── data_race.rs
    ├── double_free.rs
    ├── escape.rs
    ├── expr_walker.rs
    ├── null_safety.rs
    └── use_after_free.rs
```

**Subtasks**:
1. `CfgBuilder::build_from_hir_function(&HirFunction) → CFG` — mirror
   of `build_from_function` but consuming HIR stmts + exprs.
2. Adapt each analysis module's walker to `HirExpr` / `HirStmt` /
   `HirLValue` shapes. The lowerers in `hir_builder/expr/` are the
   inventory of patterns to cover.
3. Change `SafetyAnalyzer::analyze` signature to take `&HirProgram`
   instead of `&TypedProgram`.
4. Update `axle_cli::pipeline::run_analysis_pipeline` to pass
   `typed.hir.as_ref().unwrap()` to the safety analyzer.
5. Drop `TypedProgram.program` from `axle_hir::lib.rs`. Update callers
   of `typed.program` to use `typed.hir` directly.
6. Delete `program.clone()` from `analyzer::analyze_inner`.

**Scope**: 1 dedicated session (~5–10 commits).

---

## Priority 3 — R-01 / D-02 sentinel diagnostics

**Sites** (grep `'unwrap_or(TypeId::new(0))'` in `hir_builder/expr/`):

| File | Line | Sentinel |
|------|------|----------|
| `access.rs` | ~70 | unknown field on a non-object receiver |
| `lvalue.rs` | ~55 | assignment to a non-lvalue target |
| `scoped_path.rs` | ~33, ~39 | `Namespace::name` with unknown namespace or variant |
| `function.rs` | ~189 | (inside HIR-builder function lowering) |
| `types.rs` | ~105 | generic type param with no binding |
| `type_ops.rs` | ~59 | cast to unknown type |

**Fix**:
1. Add `ErrorCode::E0015` … `E0018` to `axle_sema/src/error.rs` with
   helper constructors (`SemanticError::method_not_found`,
   `field_not_found`, `unknown_namespace`, `invalid_cast_target` —
   some already exist, reuse where possible).
2. At each site:
   - Replace `unwrap_or(TypeId::new(0))` with a matching `Some` /
     `None` block.
   - On `None`: `ctx.err(SemanticError::…)` + `return
     HirExpr::error(span, HirType::Unit);`.
3. Add compile_fail samples for any site that doesn't already have
   one in `tests/samples/compile_fail/`.

**Scope**: 1 session, 6–8 commits.

---

## Priority 4 — LSP (L.0 + L.1 + L.2)

Prerequisites are done (L.PRE.1 ✓, L.PRE.2 ✓ in `bc7e79a`,
L.PRE.3 ✓ in `a01953a`). Foundation is ready — the rest is greenfield.

See [`lsp-roadmap.md`](lsp-roadmap.md) for the full phase ledger.

### L.0 — `axle_lsp` scaffold

**New crate**: `crates/axle_lsp/` with:

```toml
[dependencies]
tower-lsp   = "0.20"
tokio       = { version = "1", features = ["full"] }
ropey       = "1"
dashmap     = "6"
lsp-types   = "0.95"
serde_json  = "1"
axle_common = { path = "../axle_common" }
axle_sema   = { path = "../axle_sema" }
axle_stdlib = { path = "../axle_stdlib" }
axle_parser = { path = "../axle_parser" }
axle_hir    = { path = "../axle_hir" }
```

**Modules**: `server.rs`, `document.rs`, `analysis.rs`,
`diagnostics.rs`, `hover.rs`, `goto.rs`, `completion.rs`, `stdlib.rs`.

**Deliverable**: binary responds to `initialize` + empty diagnostics
on `textDocument/didOpen`.

### L.1 — Stdlib integration

Load `axle_stdlib::STDLIB_METADATA` via `bincode::deserialize` once
at startup. Always call `axle_sema::analyze_with_stdlib`, never a
hardcoded declaration list. Derive completion items from the metadata.

### L.2 — P0 features

- Diagnostics (already done via L.PRE.1 — just wire up the render
  path through `span_to_lsp_range`).
- Go-to-definition: `SpanIndex::smallest_enclosing(source, offset)`
  → resolve target span → `lsp_types::Location`.
- Hover: same lookup → render a type/signature markdown string.

---

## Priority 5 — H.3 range_binary (stdlib `Range<T>`)

Current placeholder in `hir_codegen/misc.rs::range_binary` emits an
i8 zero. Real implementation needs:

1. `Range<T>` struct in a new `crates/axle_stdlib/axle/range.axle`.
2. `HirExprKind::RangeBinary` lowering to a `StructInit` of the
   runtime `Range` type.
3. The `for x of 0..n` lowering in HIR builder must accept the new
   shape (it already does for iteration — just needs the element-type
   extraction to peel `Range<T>` → `T`).

**Blocked on**: stdlib Range design decision (inclusive/exclusive
flag? iteration via trait impl?).

---

## Priority 6 — Async refactor

**Audit**: `.claude/audit/AXLE_ASYNC_AUDIT.md`.

HIR variants `Spawn`/`Await`/`AsyncBlock` lower to null/zero
placeholders. Full support needs:

1. Coroutine representation in HIR (`HirType::Future` partially there).
2. Runtime scheduler in `axle_runtime`.
3. Futures monomorphisation pass (generates state machines).

**Blocked on**: memory pass migration (Priority 2). `axle_memory`'s
`data_race.rs` and `escape.rs` already stub async patterns; a clean
HIR-only memory pass is the foundation for real coroutine analysis.

---

## Small cleanups (drop-in afternoons)

### A.5 — `wildcard_enum_match_arm = deny`

Add `#![deny(clippy::wildcard_enum_match_arm)]` to each crate root.
Estimated 107 sites; fix each by enumerating the missing variants.
One afternoon.

### R-09 — 72 TODO/FIXME/MVP comments

Inventory:

```bash
rg -c 'TODO|FIXME|MVP' crates/
```

Of these, 15 `MVP` comments flag known-incorrect behaviour. Each
needs a ticket:

- `storage_strategy` always Heap (since H.6 MVP)
- `throw_ctx_stack` stub (retired with pass4 — comment leftover)
- `HirType::Future` null placeholder (async refactor)
- … (audit each one, file or delete)

### Nested function proper support

`stmt/mod.rs::StatementKind::Declaration(Function)` currently just
registers `f.name` in `imports_by_name` to keep the test passing.
Real support:
1. Save/restore `ctx.scope`, `ctx.current_locals`, id counters.
2. Call `function::convert` on the nested decl.
3. Emit `HirStmtKind::NestedItem(NestedItemRef::Function(fid))`.
4. Codegen: lower `NestedItem` as a LLVM-level nested function or
   hoisted function with mangled name.

### Global variable proper codegen

`identifier::check` currently returns `HirExprKind::Local(u32::MAX)`
as a placeholder for globals. Real support:
1. Add `HirExprKind::Global(GlobalId)` variant.
2. `SemaCtx` tracks `globals: Vec<HirGlobal>` with id, name, type,
   init expression.
3. Codegen lowers `Global(id)` to a load from a `@<name>` LLVM global.
4. Global initializers emit in a module-level ctor.

### Forward-reference return types

`calls::resolve_return_type` reads `ctx.program.functions[fid]` —
fine for same-position/later calls but not for forward references
of un-lowered functions (return type defaults to `Unit`). Fix:
three-pass build:
1. `preregister_ids` (current — assigns ids)
2. **New** `preregister_signatures` (walk params + return type, no
   body, populate a `fn_signatures: HashMap<FunctionId, (Vec<HirType>,
   HirType)>` table)
3. `lower_declarations` (current — bodies)

### Match pattern lowering

`HirMatchArm` carries `axle_ast::Pattern` verbatim. No `HirPattern`
yet. For exhaustiveness checks, destructuring, or pattern-based
codegen this needs designing. Low priority until a concrete use
(exhaustiveness is the most likely first client).

### Mutex blocking (H.4 follow-up)

`axle_runtime::mutex` is an advisory counter — no actual blocking.
Real support:
1. Replace the counter with `parking_lot::Mutex` per key.
2. `axle_mutex_lock` blocks; `axle_mutex_unlock` wakes.
3. Cross-thread: keyed by pointer, survives across `spawn` once
   concurrency runtime exists.

---

## Resumption checklist

- [ ] `git log --oneline -15` — most recent should be `a01953a` or
      later.
- [ ] `cargo test --workspace` → 1005 passed, 0 failed, 6 ignored,
      58 suites.
- [ ] `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.
- [ ] Next in priority order:
      1. **H.6 real TryCatch** with LLVM landing pads (Priority 1)
      2. **Memory pass migration + G.6.7** (Priority 2)
      3. **R-01 / D-02 sentinel diagnostics** (Priority 3)
      4. **L.0 LSP scaffold** (Priority 4, prerequisites done)
      5. **H.3 `Range<T>`** (Priority 5, blocked on stdlib design)
      6. **Async refactor** (Priority 6, blocked on #2)
      7. **A.5 / R-09 / misc cleanups** (when bored)

---

## Invariants to preserve

- **HIR is the only codegen path.** Do not re-add an AST fallback.
- **`try_catch_basic.axle` compiles + runs end-to-end.** Any rewrite
  of H.6 must preserve at least the happy-path sample.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics on
  bad deserialization. The `prelude.toml` → `stdlib_meta.bin` path
  is authoritative.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **No `#[ignore]` with "G.6.5 TODO"** — that category is closed.
  Do not re-introduce ignored tests pointing at it.
