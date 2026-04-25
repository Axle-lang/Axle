# axle_sema — Architectural Coherence Plan

Crate: `crates/axle_sema`  
Files analysed: 55 Rust source files, ~7 900 lines (excluding tests)  
Date: 2026-04-23  
**Status: COMPLETED.** All five proposed steps (P-01 … P-05) landed:
- P-01: `src/types.rs` deleted; `lib.rs` re-export removed.
- P-02: `src/hir_builder/flow.rs` carries the three control-flow
  walkers; return-type checking lives in
  `src/hir_builder/return_type.rs` (the shim `type_check.rs` was
  absorbed in a later cleanup).
- P-03: `src/hir_builder/passes.rs` carries `RegisterVisitor`,
  `SignatureVisitor`, `LowerVisitor`.
- P-04: `NamingCache` has the "Name → Id resolution" / "Semantic shape
  tables" section dividers in `ctx.rs`.
- P-05: `spawn` lives in `expr/access.rs` alongside `await_expr`.

Document kept for the rationale in Sections 1 and 4 (the non-goals
still apply to future work on the crate).

---

## Section 1 — Findings

### F-01: `types.rs` (crate root) is a dead public export

**Location:** `src/types.rs` (248 lines), re-exported as `pub use types::TypeChecker` in `src/lib.rs`.

`TypeChecker` operates entirely on `AxleType` (the AST layer). Zero callers exist outside the crate — the grep across all crates found no `axle_sema::TypeChecker` or `use crate::types::TypeChecker` outside the file's own tests. The HIR pipeline does not use it; all production assignability goes through `assignability.rs`. The symbol is exported as part of the crate's public API despite being unreachable from any downstream consumer.

A reader resuming the project sees two files called `types` — one at the crate root, one inside `hir_builder/` — with superficially similar names but no relationship. They must read both to understand that the root one is inert.

**What a reader has to learn to navigate around it today:** that `TypeChecker` on AST types is never called, that `hir_builder/types.rs` contains the live `resolve_type` function they actually want, and that the root `pub use types::TypeChecker` in `lib.rs` is API surface with zero callers.

---

### F-02: `hir_builder/type_check.rs` mixes three distinct concerns under one name

**Location:** `src/hir_builder/type_check.rs` (286 lines).

The file contains four unrelated walkers driven by one entry-point function `check()`:

- `BoolConditionChecker` — control-flow shape check (if/while/do-while must have bool conditions)
- `BreakContinueChecker` — control-flow validity (break/continue only inside loops/switch)
- `BareReturnChecker` — return-value presence check
- `ReturnTypeChecker` — type compatibility of `return e` expressions
- `block_terminates` / `stmt_terminates` — reachability / all-paths-return analysis

The name "type_check" matches only the fourth walker. A developer looking for "where is break-outside-loop checked" will not open `type_check.rs`. The file also duplicates the `is_subclass_or_same` function that already lives in `ctx.rs` — the late-pass version takes `&[(TypeId, HirTypeDef)]` instead of `&self` because it has no `SemaCtx` available, which is reasonable, but the duplication is invisible without reading both files.

**What a reader has to learn today:** that `type_check.rs` is the home for control-flow validity checks, not a type system file; that the duplicate `is_subclass_or_same` is intentional (different receiver shape); that `block_terminates` lives here rather than near `return_stmt.rs`.

---

### F-03: `SemaCtx` carries two distinct responsibility clusters

**Location:** `src/hir_builder/ctx.rs` (603 lines).

`SemaCtx` has two clearly separable clusters:

**Cluster A — per-function transient state** (reset between functions):
- `scope: ScopeEnv`
- `current_locals: Vec<HirLocal>`
- `current_class: Option<TypeId>`
- `current_self_param: Option<ParamId>`
- `next_hir_node_id`, `next_local_id`, `next_param_id`

**Cluster B — program-wide persistent state** (lives for the whole compilation):
- `program: HirProgram`
- `errors: Vec<SemanticError>`
- `naming: NamingCache`
- `stdlib_meta: StdlibMetadata`
- `is_stdlib_module: bool`

The distinction matters: Cluster A is saved/restored by `save_function_state` / `restore_function_state` on nested function entry. Cluster B is never saved. A new contributor cannot tell at a glance which fields are safe to read cross-function versus which will have stale values if read after a nested function.

This is not a violation that blocks anything today — the patterns are consistent — but the boundary is implicit. The `FunctionSnapshot` struct already half-documents Cluster A by listing exactly those fields, but it is private and `FunctionSnapshot` is not the type of `ctx` itself.

**What a reader has to learn today:** that `SemaCtx` has two lifetimes worth of data; to notice `FunctionSnapshot` to reconstruct the boundary; to understand why `begin_function` resets some fields but not others.

---

### F-04: `NamingCache` conflates name-to-id maps and semantic shape tables

**Location:** `src/hir_builder/ctx.rs`, `NamingCache` struct.

`NamingCache` holds two conceptually different things:

**Name resolution maps** (populated in pre-pass, consumed by name-lookup):
- `types_by_name`, `functions_by_name`, `imports_by_name`, `globals_by_name`

**Semantic shape tables** (populated as types/methods are lowered, consumed by call-checking):
- `field_layouts`, `method_tables`, `fn_return_types`, `class_type_ids`, `stdlib_handle_classes`

The first group answers "does this name exist?" The second group answers "what is the shape of this entity?" The two groups are queried by completely different callers at different phases. A reader of `access::field_access` must understand that it is reading `naming.field_layouts` (a shape table), not a name map — but the struct name says "naming".

This is navigational friction, not a correctness issue. The grouping was a net improvement over seven separate `SemaCtx` fields, but the name no longer matches the scope.

---

### F-05: `pointer_ops.rs` groups three unrelated operation families

**Location:** `src/hir_builder/expr/pointer_ops.rs` (155 lines).

The file contains:
- `address_of`, `dereference` — true pointer operations
- `spawn` — concurrency primitive (belongs semantically with `access::await_expr`)
- `refcount_inc`, `refcount_dec` — memory management operations

`spawn` is not a pointer operation — it produces a `Future`, not a pointer. It is a sibling of `await_expr` (which lives in `access.rs`). A developer looking for spawn lowering will not naturally open `pointer_ops.rs`.

The file is 155 lines and splitting it is low-cost, but the mismatch creates a search problem: spawn + await are separated across two files for no structural reason.

---

### F-06: `hir_builder/mod.rs` is 797 lines and contains three embedded visitor structs

**Location:** `src/hir_builder/mod.rs` (797 lines).

The file is the entry point (`build_hir_with_opts`, `build_with_ctx`) but also contains:
- `RegisterVisitor` — ~150 lines, pre-pass ID allocation
- `SignatureVisitor` — ~100 lines, pre-pass signature recording  
- `LowerVisitor` — ~200 lines, lowering dispatch

These are complete, independent sub-passes. Their presence in `mod.rs` inflates the file past 500 lines and means a reader of `RegisterVisitor` must scroll past the entry point infrastructure to find it.

---

### F-07: Layer boundaries are clean — no violations found

The `Cargo.toml` dependencies are correct: `axle_ast`, `axle_common`, `axle_hir` only. No upstream (codegen, runtime, CLI) imports appear anywhere in the source tree. No circular dependency exists between `hir_builder/` submodules — all imports flow from `expr/` and `stmt/` into `ctx/scope/types`, never the reverse. `assignability.rs` depends only on `axle_hir`, which is correct.

---

### F-08: `hir_builder/mod.rs` re-exports `SemaCtx`, `ScopeEnv`, `Symbol`, `SymbolKind`, `resolve_type` without narrowing

**Location:** `src/hir_builder/mod.rs` lines 32–34.

```rust
pub use ctx::SemaCtx;
pub use scope::{ScopeEnv, Symbol, SymbolKind};
pub use types::resolve_type;
```

`ScopeEnv`, `Symbol`, `SymbolKind`, and `resolve_type` are internal builder machinery. They are not part of the crate's public contract (not re-exported from `lib.rs`), so this is an intra-crate re-export that is fine in practice. However, `AnalyzeOptions` is `pub` and re-exported from `lib.rs` — the placement of its definition alongside the internal visitor structs in `mod.rs` is slightly awkward but not a violation.

---

## Section 2 — Proposed Re-architecture

### P-01: Remove or quarantine `src/types.rs`

**Old:** `src/types.rs` (248 lines) + `pub use types::TypeChecker` in `lib.rs`  
**New:** Delete the file; remove the re-export from `lib.rs`

**Rationale:** `TypeChecker` has zero external callers. It operates on `AxleType` (AST layer), which the HIR pipeline retired. Keeping it as a dead public export misleads readers and inflates the apparent API surface.

**Lines delta:** -248 lines, -1 re-export in `lib.rs`.

**Imports that change:** Only `lib.rs` (remove one `pub use`). No downstream crate uses `TypeChecker`. Two test functions inside `types.rs` disappear with the file — they test dead code.

**Prerequisite:** Confirm no external caller exists (confirmed above).

If there is any concern about breaking the public API for downstreams not visible in this repo, move the struct to `pub(crate)` and remove it from `lib.rs` as a conservative first step; delete the file in a follow-up once consumers have a full release cycle.

---

### P-02: Split `hir_builder/type_check.rs` into `flow.rs` + keep return-type check

**Old:** `src/hir_builder/type_check.rs` (286 lines)  
**New:**
- `src/hir_builder/flow.rs` (~200 lines) — `BoolConditionChecker`, `BreakContinueChecker`, `BareReturnChecker`, `block_terminates`, `stmt_terminates`, the local `is_subclass_or_same` clone
- `src/hir_builder/type_check.rs` remains but slimmed to `ReturnTypeChecker` only (~80 lines)

**Rationale:** `BoolConditionChecker` and `BreakContinueChecker` are control-flow validators, not type rules. Renaming their home file makes "where is break-outside-loop enforced?" a 5-second scan.

**Lines delta:** `type_check.rs` shrinks by ~200 lines; new `flow.rs` is ~200 lines. Net: +0.

**Imports that change:** `hir_builder/mod.rs` adds `pub mod flow;` and calls `flow::check_flow(...)` alongside `type_check::check(...)`, or both are merged into one `late_checks::check()` call. ~3 call sites in `build_with_ctx`.

**Alternative:** Rename `type_check.rs` to `late_checks.rs` and add a comment taxonomy at the top. Zero file count change, but the name is still imprecise. The split is cleaner.

---

### P-03: Extract `RegisterVisitor`, `SignatureVisitor`, `LowerVisitor` from `hir_builder/mod.rs`

**Old:** All three embedded in `src/hir_builder/mod.rs` (~450 lines of visitor code)  
**New:** `src/hir_builder/passes.rs` (~450 lines)

`mod.rs` retains: entry-point functions (`build_hir_with_opts`, `build_with_ctx`, `synthesize_imports`, `preregister_ids`, `preregister_signatures`, `lower_declarations`), `AnalyzeOptions`, and helper functions `reg_fn`, `reg_type`, `push_type`. The callers of the visitor structs stay in `mod.rs`; only the struct definitions and their `impl DeclarationVisitor` blocks move.

**Rationale:** The three visitors are self-contained compiler passes. Burying them in `mod.rs` inflates it to 797 lines and forces a reader of any one pass to scroll past the infrastructure of the others.

**Lines delta:** `mod.rs` shrinks from 797 to ~350; new `passes.rs` is ~450. Net: +0.

**Imports that change:** `passes.rs` imports `super::{reg_fn, reg_type, push_type, ctx::SemaCtx, declaration_visitor::DeclarationVisitor, types, function, type_def}`. `mod.rs` gains `mod passes; use passes::{RegisterVisitor, SignatureVisitor, LowerVisitor};`. ~10 internal `use` lines touched.

---

### P-04: Rename `NamingCache` fields comment, or split into `NameIndex` + `ShapeTables`

**Old:** `NamingCache` with 9 mixed fields in `ctx.rs`

**Option A (low-cost):** Add a doc comment section divider inside `NamingCache`:
```rust
// ── Name → Id resolution (pre-pass, read throughout) ──────────────────
pub types_by_name: ...,
pub functions_by_name: ...,
pub imports_by_name: ...,
pub globals_by_name: ...,

// ── Semantic shape tables (populated during lowering) ──────────────────
pub field_layouts: ...,
pub method_tables: ...,
pub fn_return_types: ...,
pub class_type_ids: ...,
pub stdlib_handle_classes: ...,
```

**Option B (heavier):** Split into `NameIndex` and `ShapeTables`, both fields on `SemaCtx`. Requires touching every `ctx.naming.field_layouts` call site (~30 call sites) to become `ctx.shapes.field_layouts`.

**Recommendation:** Option A. It documents the two-phase nature without churn. Option B is not warranted until the crate grows another pass that consumes only one half.

**Lines delta:** +8 comment lines in `ctx.rs`.  
**Imports that change:** 0.

---

### P-05: Move `spawn` from `pointer_ops.rs` to `access.rs`

**Old:** `pointer_ops::spawn` (15 lines) in `src/hir_builder/expr/pointer_ops.rs`  
**New:** `access::spawn` in `src/hir_builder/expr/access.rs`

**Rationale:** `spawn e` and `await future` are two halves of the same concurrency expression surface. They are already dispatched adjacently in `expr/mod.rs`. Keeping them in the same file removes the `pointer_ops` — concurrency conflation.

**Lines delta:** `pointer_ops.rs` shrinks by 15 lines; `access.rs` grows by 15 lines. Net: 0. `expr/mod.rs` `dispatch`: 1 import change.

**Imports that change:** `expr/mod.rs` changes `pointer_ops::spawn` → `access::spawn` at one call site.

---

### Proposed final layout of `hir_builder/`

```
hir_builder/
├── mod.rs              (~350 lines — entry points, AnalyzeOptions, helpers)
├── ctx.rs              (603 lines — SemaCtx, NamingCache with comment dividers)
├── scope.rs            (191 lines — unchanged)
├── types.rs            (370 lines — resolve_type, unchanged)
├── type_def.rs         (354 lines — struct/class/enum/alias lowering, unchanged)
├── declaration_visitor.rs (94 lines — DeclarationVisitor trait, unchanged)
├── passes.rs           (NEW, ~450 lines — RegisterVisitor, SignatureVisitor, LowerVisitor)
├── function.rs         (306 lines — unchanged)
├── function_builder.rs (203 lines — unchanged)
├── builtins.rs         (36 lines — unchanged)
├── stdlib_class.rs     (498 lines — unchanged)
├── type_check.rs       (~80 lines — ReturnTypeChecker only after split)
├── flow.rs             (NEW, ~200 lines — BoolConditionChecker, BreakContinueChecker, BareReturnChecker, termination analysis)
├── escape.rs           (317 lines — unchanged)
├── exception_check.rs  (135 lines — unchanged)
├── ownership_check.rs  (124 lines — unchanged)
├── expr/               (unchanged, 23 files; spawn moves to access.rs)
└── stmt/               (unchanged, 9 files)
```

**Crate-root changes:**

```
src/
├── lib.rs              (remove `pub use types::TypeChecker`)
├── assignability.rs    (unchanged)
├── error.rs            (unchanged)
├── hir_builder/        (as above)
├── span_index.rs       (unchanged)
└── types.rs            (DELETED)
```

---

## Section 3 — Execution Order

Each step leaves the crate compiling and all tests green.

**Step 1 — Confirm and remove `TypeChecker`**

Run `grep -rn "TypeChecker" $(cargo metadata --format-version 1 | jq -r '.workspace_root')` to confirm zero external callers. Then:
1. Delete `src/types.rs`.
2. Remove `pub mod types;` and `pub use types::TypeChecker;` from `src/lib.rs`.
3. `cargo test -p axle_sema` — tests must stay green.

Commit: `remove dead TypeChecker (AxleType-based, zero callers)`

---

**Step 2 — Extract `flow.rs` from `type_check.rs`**

1. Create `src/hir_builder/flow.rs` with `BoolConditionChecker`, `BreakContinueChecker`, `BareReturnChecker`, `block_terminates`, `stmt_terminates`, the local `is_subclass_or_same` helper.
2. Add a single `pub fn check_flow(program: &HirProgram, errors: &mut Vec<SemanticError>)` that calls the three walkers. Rename the reachability helpers to `pub(super)` so they stay accessible from within `hir_builder`.
3. Trim `type_check.rs` to `ReturnTypeChecker` + its `check(...)` function only.
4. In `hir_builder/mod.rs`: add `pub mod flow;`, change `build_with_ctx` to call `flow::check_flow(...)` and `type_check::check(...)` sequentially (or fold both under a single `late_checks::check` call).
5. Add `pub mod type_check;` remains; `pub mod flow;` added.
6. `cargo test -p axle_sema`.

Commit: `split type_check.rs → flow.rs (control-flow validators) + type_check.rs (return type)`

---

**Step 3 — Extract visitor passes from `hir_builder/mod.rs`**

1. Create `src/hir_builder/passes.rs`. Move the three struct definitions and their `impl DeclarationVisitor` blocks there verbatim.
2. Move the `reg_fn`, `reg_type`, `push_type` free functions to `passes.rs` (they are only called from visitor impls).
3. In `mod.rs`: add `mod passes; use passes::{RegisterVisitor, SignatureVisitor, LowerVisitor};`.
4. `cargo test -p axle_sema`.

Commit: `extract RegisterVisitor/SignatureVisitor/LowerVisitor into passes.rs`

---

**Step 4 — Move `spawn` to `access.rs`**

1. Cut `pub fn spawn(...)` and its helpers from `pointer_ops.rs`.
2. Paste into `access.rs`.
3. In `expr/mod.rs`, change the one `pointer_ops::spawn` call to `access::spawn`.
4. `cargo test -p axle_sema`.

Commit: `move spawn lowering to access.rs alongside await_expr`

---

**Step 5 — Add `NamingCache` comment dividers (Option A)**

1. Edit `ctx.rs`: insert two doc-comment section headers inside `NamingCache` separating name-resolution fields from shape-table fields.
2. `cargo fmt`, `cargo test -p axle_sema`.

Commit: `document NamingCache two-phase field groups`

---

## Section 4 — Non-Goals

- **Do not split `hir_builder/expr/calls.rs` (389 lines).** It handles both function-call and method-call resolution. The two paths share `check_call_signature`, `resolve_return_type`, and the builtin lookup — separating them would require either duplication or a shared helper file, adding more navigation cost than it saves. The file is large but cohesive.

- **Do not split `hir_builder/stdlib_class.rs` (498 lines).** It is a single-purpose synthesis pass for stdlib class FFI stubs. Its length is justified by the number of HIR node types it must construct. Splitting it would produce fragments that are meaningless without each other.

- **Do not split `SemaCtx` into two structs.** The save/restore pattern (`save_function_state` / `restore_function_state`) requires both clusters to live on the same value so they can be mutated atomically. Splitting would require passing two mutable references through every call that currently takes `&mut SemaCtx`, imposing a large churn with marginal readability gain.

- **Do not rename `hir_builder/expr/pointer_ops.rs` to `memory_ops.rs`.** Moving `spawn` to `access.rs` (Step 4) leaves the file with `address_of`, `dereference`, `refcount_inc`, `refcount_dec` — all genuinely pointer/memory operations. The name becomes accurate without renaming.

- **Do not reorganise `expr/` further.** All 22 remaining files are one-concern-per-file at reasonable sizes (50–361 lines). `allocation.rs` at 361 lines covers `new`, `arena_allocate`, `malloc`, `struct_init` — four allocation paths that share context and helper functions. `access.rs` at 311 lines covers field access, safe field access, and await — three related member-expression forms. Neither warrants splitting.

- **Do not touch `escape.rs`, `exception_check.rs`, `ownership_check.rs`.** These are late-pass HIR walkers, each with a single responsibility, already correctly placed.

- **Do not change any public API signatures.** `analyze`, `analyze_with_stdlib`, `analyze_stdlib_module`, `analyze_with_opts`, `SemanticError`, `ErrorCode`, `HirProgram`, `NodeId`, `SpanIndex`, `AnalyzeOptions` — all stay identical. `TypeChecker` removal is the only public-API change; it is dead code with no external callers.
