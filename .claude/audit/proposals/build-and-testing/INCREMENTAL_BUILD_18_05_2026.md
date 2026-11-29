# Axle — Design of a fine-grained incremental build system

> **Status.** Design and implementation plan; the query system is still to be built.
> A **first coarse slice exists**: `crates/6-tools/axle_cli/src/build_cache.rs`
> (`axle build --incremental`, opt-in) — a content-addressed cache of the whole artefact that skips codegen + link when nothing that determines the output has moved. Its header says so itself: "deliberately whole-artefact, not per-`FunctionId`". This document describes the fine granularity that this slice does not reach.
> **Scope.** `axle_cli`, `axle_parser`, `axle_sema`, `axle_codegen`, `axle_hir`, interfaces `axle_runtime` / `axle_stdlib`.
> **Date.** 18 May 2026. The `file.rs:line` citations have drifted since. Several paths named in the body no longer exist (`axle_db`, the `queries/` folders, `hir_passes/transforms_schedule/`, the `.claude/docs/incremental/` and `sema/` pages, `tests/incremental/`); the body still names them as the plan's targets.
> **Strong hypothesis.** The compiler remains a single binary (`axle build foo.axle` → `foo.exe`). Incrementality operates **within** one invocation (a live LSP workspace, a `--watch` mode) **and between** invocations (an on-disk cache under `target/.axle-db/`).

> Last review: 2026-11-29

---

## §0. Preamble

### 0.1 Sources read

In order of relevance to this design:

- **Architecture/pipeline.**
  - `.claude/docs/overview/{philosophy,pipeline,crate-layout}.md`
  - `.claude/docs/sema/pipeline/{overview,pre-passes,config}.md`
  - `.claude/docs/sema/lowering/{ast-to-hir-contract,lower-ctx,type-resolution,stdlib-class-synthesis,int-eval}.md`
- **Code pipeline.**
  - `crates/6-tools/axle_cli/src/pipeline/{mod,front,emit,workspace}.rs` — orchestrator (`front::run_analysis_pipeline`, `emit::compile_emit_with_opts`, `workspace::compile_workspace_emit`)
  - `crates/2-sema/axle_sema/src/lib.rs` + `crates/2-sema/axle_sema/src/hir_builder/mod.rs` — entry points `analyze_with_opts` / `analyze_workspace` + `build_with_ctx`, the phase orchestration living in `hir_builder/pipeline/orchestrate.rs`
  - `crates/2-sema/axle_sema/src/hir_builder/passes/` (`preregister_ids`, `preregister_signatures`, `lower_decls`)
  - `crates/2-sema/axle_sema/src/hir_analyses/` (`may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, … and the table `schedule.rs`)
  - `crates/2-sema/axle_sema/src/hir_passes/{pipeline.rs,transforms_schedule/}`
  - `crates/2-sema/axle_sema/src/hir_builder/tables/mod.rs` (`IdTable`, `freeze()`)
  - `crates/2-sema/axle_sema/src/hir_builder/ctx/{lower_ctx,function_ctx,snapshot}.rs`
  - `crates/0-base/axle_hir/src/query/span_index.rs` (`SpanIndex`, consumed by the LSP)
  - `crates/3-codegen/axle_codegen/src/compiler/emit.rs` — `Compiler::compile_hir_to_{ir_str,binary,bitcode,asm,object}`
  - `crates/3-codegen/axle_codegen/src/hir_codegen/{mod,ctx/program_codegen}.rs` — `ProgramCodegen::compile`, the 3-pass
  - `crates/3-codegen/axle_codegen/src/hir_codegen/functions/{declare,emit_body}.rs`
  - `crates/0-base/axle_hir/src/{lib,ids}.rs` + `program/mod.rs`
  - `crates/1-frontend/axle_parser/src/lib.rs` (entry `parse`)
  - `crates/6-tools/axle_lsp/src/{analysis,server,document}.rs` — `analyze_once`, `last_good_analysis`
  - `crates/6-tools/axle_lsp/src/stdlib.rs`
- **Audits / roadmap / rules.**
  - `.claude/roadmap/README.md` (in full, §7 LSP Phase 5 + §10 maintenance)
  - `.claude/roadmap/lsp-roadmap.md`
  - the sprint-02 sema/codegen, hir_builder↔codegen, and perf audits (git history)
  - `.claude/rules/CONVENTIONS.md` (CONV-001…038, Result/Option constraints, no-unwrap, etc.) and `ARCHITECTURE.md` (R-01…R-09)
- **`Cargo.toml`** workspace (27 members, `Cargo.toml` L3-L31, plus the two excluded fuzz crates).
- **Tooling.** `tools/watchdogs/check_layers.sh`. The diagnostic-message rules (CONV-009, CONV-024) are held by `axle_internal_lint`, not by watchdog scripts (`.claude/rules/CONVENTIONS.md`).

### 0.2 Current state — systematic full rebuild

The `axle_cli::pipeline` recompiles **everything** on every invocation (except `--incremental`, see point 4):

```
source : &str ──► tokenize_with_source ──► axle_parser::parse ──► axle_sema::analyze_with_opts ──► axle_codegen::Compiler::compile_hir_to_binary ──► lld
                  (full file)               (full Program)         (full HirProgram, 6 phases)    (full LLVM Module, 3 pass)        (full link)
```

No fine-grained incrementality exists. What does exist:

1. **`OnceLock` on `stdlib_metadata()`** in `axle_cli/src/pipeline/mod.rs` (`static CELL`, L181-L182) — deserialises, once per process, the merge of `axle_stdlib::STDLIB_METADATA` and `axle_runtime::RUNTIME_METADATA` (`pipeline/mod.rs:171-202`). It would persist across the compilations of an `axle build --watch` run if such a mode existed; today the process exits after each invocation (no `--watch` flag exists in `cli_args.rs`).
2. **`Document::last_good_analysis`** (`axle_lsp/src/document.rs:70`) — keeps the last successful `Analysis` so that hover/completion keep working while the user types invalid code. **This is not a cache**, it is a fallback; every keystroke (after the debounce `dispatch.rs::DEBOUNCE_MS` = 150 ms, `dispatch.rs:19`) re-runs the full `analyze_once` (`axle_lsp/src/analysis.rs:64`).
3. **Codegen LLVM bitcode embedded** in `axle_stdlib` — the standard library is precompiled at build time of the compiler and linked into the user binary via `axle_codegen::binary`. It is a cache **between builds of the compiler**, not between builds of the user.

4. **Whole-artefact cache** — `axle_cli/src/build_cache.rs`, behind `axle build
   --incremental` (opt-in, `cli_args.rs:217`). The key folds in the resolved source, the input and output paths, the `--emit` kind, every option that affects codegen, the `STDLIB_SOURCE_FINGERPRINT` (`axle_stdlib/src/lib.rs:67`) and the mtime of the compiler executable itself. It skips codegen + `lld` on a no-op rebuild, and can only cause an unnecessary rebuild, never serve a stale artefact. It is all-or-nothing: one changed character in any function rebuilds everything.

There is no AST cache, no HIR cache, no user LLVM IR cache, no analysis cache — that is, no granularity below the artefact. The compiler stays *batch* inside a build.

### 0.3 Baseline measurements

> **`axle build --timings` exists** (`axle_common::Profiler`) and prints the cost per phase (`cli_args.rs:140`). The table below predates it: its figures are **estimated** from the size of the code and from other compilers, never measured here. **Take a real reading before sizing anything on it** — stage 7 in particular is sized by this table.

The orders of magnitude below are estimated from the size of the code (Rust lines, pass complexity) and from knowledge of similar Rust/clang compilers:

| Phase | Relative cost (single file ~1 kLOC) | Realistic incremental target |
|---|---:|---:|
| Tokenize | ~1 % | unchanged (file-level cache trivial) |
| Parse | ~5 % | unchanged |
| Sema pre-passes (3 visitors) | ~10 % | function-level cache |
| Sema transforms (Phase A+B) | ~5 % | function-level cache |
| Sema checks (5 walkers) | ~10 % | function-level cache |
| Sema analyses (10 passes) | ~10 % | function-level cache for local passes, memoised fixpoint for global passes (may_throw) |
| Codegen 3-pass | ~25 % | function-level LLVM cache + bitcode |
| **LLVM opt + emit** (`run_passes("default<O…>")` + `write_to_file`) | ~30 % | **priority expected gain**: avoid re-running LLVM on unchanged functions |
| **lld** | ~5 % | still necessary but short |

**Gain assumptions**:

- **Trivial edit** (add a line `let x = 1;` in **one** function out of 100): from 100 % of the time to **~5 %** (parse + sema of one fn + codegen + opt of one fn + full relink).
- **No-op rebuild** (nothing changed): down to **~1-2 %** (fingerprint check + possible relink — ideally a full skip through the fingerprint of the final binary).
- **Public signature edit** (API change of a fn called by 50 others): ~30 % of the time (the 51 functions must re-run codegen + LLVM opt).
- **Worst case** (edit of the root `main.axle` or of the standard library): ~100 % — by construction a full rebuild, nothing better is possible.

### 0.4 Note on the "multi-file" scope

`axle_ast::Program` is still the unit of one file — `{ declarations, span }` (`crates/0-base/axle_ast/src/program.rs:12`) — but the **multi-crate workspace exists above it**: `axle_project` reads an `axle.toml` manifest, `axle_cli/src/pipeline/workspace.rs` compiles N `axle_project::CrateUnit` into a single `HirProgram` via `axle_sema::analyze_workspace`, each crate carrying its `CrateId` and its `SourceId` in one shared `SourceMap` (`crates/0-base/axle_diagnostics/src/source.rs:85`), and `pipeline/front.rs` merges the sibling modules of one crate before analysis.

File-level incrementality therefore already has a user meaning: the cache units are the module and the crate, not only the target passed on the command line. The query system remains designed for both — the `SourceId` key is polymorphic — but the "strong" interpretation no longer has to be obtained first: it is there.

---
## §1. Audit of current incrementability

### 1.1 Overview by phase

| Phase | Natural granularity | Blocker to incrementality | Effort to lift |
|---|---|---|---|
| Lex | file-level | none | trivial |
| Parse | file-level | none | trivial |
| Pre-pass 1 — `preregister_ids` | **program-level (Vec<Decl>)** | allocates sequential `FunctionId` / `TypeId` from `program.functions.len()` | refactor IDs |
| Pre-pass 2 — `preregister_signatures` | program-level | depends on the IdTable populated by pre-pass 1 | follows from the previous one |
| Pre-pass 3 — `lower_decls` | function-level (in theory) | `LowerCtx` carries the whole `HirProgram`, and the `HirNodeId` allocation (`node_ids: NodeIdAllocator`) is global | separate the program from the expression in `LowerCtx` (B-02) |
| Transforms pre-check (`const_fold`, `escape::promote_stack_allocations`, idioms) | function-level | mutates `HirProgram` directly, but with no cross-fn dependency other than the signature | easy |
| Blocking checks (`ownership`, `exception_check`, `flow`, `return_type`, `range_check`, `double_await`, `unsupported_features`) | function-level, pure read | no write after this stage; reads the callees' signature for `exception_check` | easy |
| Post-check transforms (`inline_trivial`, `dce`, `strength_reduce`, `slot_class`, `monotonic_break`, `unzeroed_alloc`) | function-level (except `inline_trivial`, which reads the bodies of the callees) | explicit inter-function dependency | tractable |
| Read-only analyses (`may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `inline_decision`) | mixed: function-local for 8 of 10, module-level fixpoint for `may_throw` and, indirectly, `tail_call` | fixpoint over the call graph | dedicated fixpoint memoisation |
| Codegen pass 1 — `decl_types` | program-level | iterates `hir.types` sequentially, feeds `mcg.type_mapper` | easy: type-level caching |
| Codegen pass 2 — `functions::declare` | program-level but function-level in shape | writes `mcg.functions[fid.0]` indexed by `FunctionId` | the pivot index must be stable across edits |
| Codegen pass 3 — `functions::emit_body` | **pure function-level** | `emit_body(self, i, f)` is strictly function-local; reads the module for the runtime helpers declared lazily | **the most immediate point of incrementality** |
| LLVM opt (`module.run_passes`) | module-level | runs over the whole LLVM `Module` in one go | manageable granularity through per-function bitcode caching (LLVM Module-level merge at the end) |
| Object emit (`write_to_file`) | module-level | depends on the final Module | no point caching: fast once the Module is ready |
| Link (`lld`) | binary-level | depends on the object + runtime/stdlib libs | always replayed if the object changes |

### 1.2 Passes already locally incrementalisable

Good news, much more than I feared when I started the audit:

1. **Most read-only analyses are function-local.** The table
   `hir_analyses/schedule.rs` holds about fifty direct rows today (52 `analysis!`,
   4 `rewrite!`, plus the `bounds_rows()` extension); the eight below remain
   representative of the shape:
   - `purity::run` (`hir_analyses/effects/purity.rs:78`) — walk of a body, output in `program.purity` keyed by `FunctionId`. No inter-function dependency.
   - `termination::compute` (`hir_analyses/effects/termination/`) — same.
   - `arena_usage::compute` (`hir_analyses/effects/arena_usage.rs:31`) — same.
   - `ctor_init::run` (`hir_analyses/memory/ctor_init.rs`) — per class, but reads only the class definition, not the other bodies.
   - `loop_shape::run` (`hir_analyses/loops/loop_shape.rs`) — function-local.
   - `main_signature::run` (`hir_analyses/abi/main_signature.rs:14`) — touches only `main`.
   - `param_abi_attrs::run` (`hir_analyses/abi/param_abi_attrs.rs:61`) — function-local per parameter.
   - `inline_decision::run` (`hir_analyses/dispatch/inline_decision.rs:43`) — reads the body of the fn, classifies it.

   Each can become a query `fn analyze_X_of_function(db, fid) -> XInfo` memoised by `(FunctionId, fingerprint_of_body)`.

2. **`tail_call::compute`** (`hir_analyses/effects/tail_call.rs:41`) is local: it marks the `HirNodeId` of the tail-call sites in the body. Function-local.

3. **The blocking checks are almost all function-local**: `ownership` (`hir_checks/ownership`), `flow`, `return_type` (`hir_checks/types/return_type.rs`), `range_check` (`hir_checks/types/range_check.rs`), `double_await` (`hir_checks/concurrency/double_await`), `unsupported_features` (`hir_checks/unsupported_features.rs`) need only the signature of the callees, not their body. `exception_check` (`hir_checks/exceptions/exception_check.rs`) reads a callee's `throws` clause (signature only).

4. **Phase A transforms** (`const_fold` `hir_passes/numeric/const_fold.rs`, `peephole`, `abs_idiom`, `array_idioms`, `strength_reduce`) are function-local.

5. **`escape::promote_stack_allocations`** (`hir_passes/memory/escape/mod.rs:195`) is function-local.

6. **`dce`** (`hir_passes/redundancy/dce.rs`) is function-local.

7. **`slot_class`** (`hir_passes/memory/slot_class/`) is function-local.

8. **`unzeroed_alloc`** (the name used in `hir_analyses/schedule.rs` today) and **`monotonic_break`** (`hir_passes/loops/monotonic_break/`) are function-local.

### 1.3 Passes with global effects that prevent incrementality

The *real* obstacles:

1. **`preregister_ids` + `IdTable`** (`hir_builder/passes/preregister_ids.rs` + `hir_builder/tables/mod.rs`).
   - Allocates `FunctionId(N)` sequentially from `program.functions.len()` (`ctx.program.push_function`, `preregister_ids.rs:50-67`).
   - If a function is removed from the source file, **all the following `FunctionId`s shift**.
   - The `IdTable` is then `freeze()`d — frozen in the sense that nobody can add a function without triggering the panic in `assert_unfrozen` (`hir_builder/tables/names.rs:161-174`).
   - **Consequence**: no stability across edits. A query `compute_hir_function(fid)` cannot reuse the previous result if `fid` no longer designates the same function.

2. **`HirProgram` is a Vec<HirFunction>** indexed by `FunctionId.0`, with density asserted by `HirProgram::assert_well_formed` (`crates/0-base/axle_hir/src/program/invariants.rs:28`): `functions[i].id.0 == i`, likewise for `lambdas` and `types`.
   - Same shift problem as in point 1.
   - Standard solution (rustc, salsa): **content-addressed interning** via a stable `DefPath` (e.g. `(crate_id, "module::submodule::fn_name")`) + a `DefPath ↔ FunctionId` table rebuilt at each session.

3. **`ModuleCg::functions: Vec<Function<'ctx>>` indexed by `FunctionId.0`** (`hir_codegen/ctx/module_cg.rs`; the field is private and `declare_function` is its only writer, with `frozen` set after pass 2).
   - Same invariant on the LLVM side: `FunctionValue`s are pushed in `FunctionId` order. `freeze()` after pass 2.
   - **Consequence**: if `FunctionId` changes, the LLVM index changes. A cached function must be found by its symbol name, not by its index.

4. **Global allocation of `HirNodeId`s** (`LowerCtx.node_ids: NodeIdAllocator`, `hir_builder/ctx/lower_ctx.rs`, and the high-water mark carried by `HirProgram`: `program.next_node_id`, written through `HirProgram::set_node_id_watermark`, `axle_hir/src/program/mint/node_id_alloc.rs`).
   - Monotonic counter shared by all the functions of the `Program`.
   - For cross-edit persistence, two options: (a) reallocate from zero at each function-level query (then `HirNodeId` is *local* to a fn), (b) keep a global counter with a map `(FunctionId, local_hir_node_id) → global_hir_node_id`.
   - Option (a) is simpler and breaks less. But: `program.next_node_id` is also consumed by `inline_trivial` to clone bodies — the inliner must then switch to **function-local** IDs or to a separate counter per destination fn.

5. **`StringId` interning at the `HirProgram` level** (`HirProgram::intern_string`, `axle_hir/src/program/doors.rs`).
   - `program.strings` is shared among all the functions; global deduplication via `string_index`.
   - **For incrementality**: turn it into a purely functional interning via a content-addressed hash (e.g. `StringId = Hash128(bytes)`), or maintain a cross-session re-mapping table.

6. **`stdlib_handle_classes: HashSet<TypeId>`** (`axle_hir/src/program/hir_program.rs`) — filled by `stdlib_class` during lowering. Cross-function.
   - To be cached at the level of the type table, by `StableTypeId`.

7. **Global analyses** — `may_throw` is a fixpoint over the call graph (`hir_analyses/effects/may_throw.rs`): a worklist over the reverse call graph, O(N+E). The worklist now runs in the kernel engine `axle_sema_kernel::dataflow::propagate_joined` (`axle_sema_kernel/src/dataflow/worklist/sets.rs`). For incrementality:
   - Keep the previous version of the result.
   - Identify the functions whose **seed set** (`throws T` clause OR direct `throw` OR unresolved calls) has changed.
   - Keep the functions whose callees have not changed.
   - Recompute the propagation **only from the modified seeds** via the same worklist (which converges quickly if few seeds move).

8. **`stdlib_meta.bin`** — embedded in the compiler binary (the blob `STDLIB_METADATA`, `crates/5-stdlib/axle_stdlib/src/lib.rs`). Compiler version stamp ⇒ cache stamp.

### 1.4 Global states to eliminate or isolate

Exhaustive census:

| Global state | Location | Incremental strategy |
|---|---|---|
| `IdTable` (name→id) | `hir_builder/tables/mod.rs` | rebuilt each session, derived from a cached `DefPath` table |
| `LowerCtx.naming.signatures` | `hir_builder/ctx/lower_ctx.rs` | extracted into a memoised `compute_function_signature` query |
| `LowerCtx.node_ids` (`NodeIdAllocator`) | idem | reallocated per fn; see §1.3.4 |
| `LowerCtx.errors` | idem | extracted: each query has its own `Vec<SemanticError>`; aggregation at the output |
| `LowerCtx.stdlib_meta` | idem | shared immutable, identified by the hash of the `stdlib_meta.bin` blob |
| The interning table behind `HirProgram::intern_string` (`strings` + its index) | `axle_hir/src/program/doors.rs` | content-addressed (`StringId = u32` that *is* the index into the session table) or stable hash across sessions |
| The `HirNodeId` allocator carried by the program | `axle_hir/src/program/mint/node_id_alloc.rs` | see above |
| The fact tables on `HirProgram` — `purity`, `termination`, `tail_call_sites`, `cold_functions`, `subclass_closure`, `field_slots`, `nonneg_values`, `fn_entry_facts` / `fn_exit_summaries`, … (53 `pub` fields today) | `crates/0-base/axle_hir/src/program/hir_program.rs` | memoisable by `FunctionId` (or by `TypeId` / `HirNodeId` depending on the key) |
| `ProgramCodegen.mcg.functions` | `hir_codegen/ctx/module_cg.rs` | see §1.3.3 — keyed by symbol name for cross-session |
| `ProgramCodegen.mcg.string_globals / cstring_cache / arena_globals` | idem | lazy globals; rebuildable from the emitted functions |
| `ProgramCodegen.mcg.thunk_counter` | idem | deterministic if the emission order of the thunks is stable — it is if one sorts by `FunctionId.0` |
| `OnceLock CELL` in `stdlib_metadata()` | `axle_cli/src/pipeline/mod.rs:181-182` | **contradicted by B-11**, which asks to eliminate it so that `StdlibMetadata` becomes an input of the `Db` with its hash as fingerprint. B-11 is the right answer; this line is the old one. |

### 1.5 Drift between the current code and a clean query-based design

| Aspect | Today | Clean query-based |
|---|---|---|
| Pipeline input | `&str` + `path: &str`, separate | `SourceId` (indirect reference to a bytes blob in the DB) |
| `SourceMap` | created and discarded at each call of the pipeline | owned by the DB; persistent across sessions |
| Sema input | `analyze_with_opts(&program, opts) -> Result<HirProgram, Vec<SemanticError>>` | decomposable into queries: `parse(SourceId) -> Ast`, `module_signatures(ModId) -> SigTable`, `hir_function(DefPath) -> Result<HirFunction, Vec<SemErr>>`, etc. |
| Analyses | successive passes inside a largely monolithic `build_with_ctx` | each pass becomes `analyze_X(DefPath) -> XInfo` |
| Codegen input | `compile_hir_to_binary(&hir)` | decomposable into queries: `llvm_function_bitcode(DefPath) -> Vec<u8>` + final assembly not cached (lld) |
| Storage | no persistence | `axle_db` owns the on-disk DB, lazily loaded |
| Errors | `Vec<SemanticError>` aggregated at once, sorted at the end | errors cached **per query**; aggregation/sorting at the pipeline output |
| Invalidation strategy | full rebuild | red/green marking + fingerprint check (as in rustc) |

The gap is large but **structural and linear** (no exotic algorithmic refactor). It is essentially: (a) introduce a query layer above the existing passes, (b) move global counters to local counters, (c) introduce `StableId` / `DefPath` above the numeric `*Id`s.

### 1.6 Good points already in the account

- The analyses are already separated into named passes in `hir_analyses/`, each with a clear `compute` / `run` function, and **declared in a table** (`hir_analyses/schedule.rs`: label, `requires`, entry point, `analyses_run` bit flipped), the table being executed by the L0 scheduler `axle_sema_kernel::pass::Pipeline`. The order is already validated data, not prose.
- The contract **sema decides, codegen transcribes** guarantees that codegen never re-derives an analysis — so `HirFunction` and its analysis metadata can be cached, and the LLVM IR will be reproducible.
- HIR dispatch is exhaustive (no `_ =>`), so a change of variant breaks compilation → we do not risk silently mismatching codegen vs. a sema cache.
- Errors are sorted deterministically (`(span.start, code)`).
- `ModuleCg.frozen` + `IdTable::frozen` already codify the idea of a "write-once phase" — it is half of the path toward red/green marking.
- `hir_analyses/effects/may_throw.rs` is already a worklist over the reverse call graph, so *by construction* ready for fixpoint incrementality (it is enough to start from a non-empty state).

---
## §2. Target architecture

> **State (checked 2026-11-29).** Everything in §2 is a target design: the crate `axle_db`, the `queries/` modules, the watch mode and the stamp types are not in the tree (`crates/0-base/axle_db` absent; no `SpanIgnoringHasher`, `CompilerVersion` or `WATCH_DEBOUNCE_MS` in `crates/`; no `postcard` dependency). See the table in "Limits / Uncabled".

### 2.1 Overview

A new crate **`axle_db`** (L1, no domain dependency) hosts:
- the **query system** (trait `Query`, registry, executor, dependency graph),
- the **fingerprint store** (stable hash of the inputs),
- the **cache** (memory + disk),
- the **persistence** (postcard).

All the other crates expose **queries** consumed through the `Db`. The domain logic stays in the domain crates; `axle_db` has no knowledge of `HirFunction`, `Ast`, `LLVM`.

Layering:

```
                                      ┌──────────────┐
axle_cli (L4) ──────────────────────► │              │
axle_lsp (L4) ──────────────────────► │   axle_db    │ (L1 — pure query/cache infrastructure)
                                      │              │
axle_parser  (L2) ────► provides ───► │  trait Query │
axle_sema    (L2) ────► provides ───► │              │
axle_codegen (L3) ────► provides ───► │              │
                                      └──────────────┘
                                             ▲
                                             │  (only axle_common, axle_diagnostics, serde, postcard,
                                             │   parking_lot, ahash — no domain dependency)
                                             ▼
                                      ┌──────────────┐
                                      │ axle_common  │
                                      │ axle_diag    │
                                      └──────────────┘
```

Conformance with **R-06**: `axle_codegen` keeps depending only on `axle_common`, `axle_diagnostics`, `axle_hir`, its L0 kernel `axle_codegen_kernel` and `axle_db` (which is L1). The rule text lives in `.claude/docs/overview/crate-layout.md` (R-06 as written there lists the first three and the kernel; `axle_db` is the addition this design would make).
Conformance with **R-01…R-09**: `axle_db` is L1, so importable from everywhere.

### 2.2 Fine dependency graph between units

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                          INPUTS layer (sources)                             │
│                                                                             │
│   ┌────────────────┐         ┌─────────────────────┐                       │
│   │ SourceFile(id) │ ◄────── │ CompilerVersionStamp│ ◄── version + git SHA │
│   │   bytes        │         │   (singleton)       │                       │
│   │   path         │         └─────────────────────┘                       │
│   │   mtime        │                                                       │
│   └──────┬─────────┘         ┌─────────────────────┐                       │
│          │                   │ StdlibBlobHash      │ ◄── hash of the bin blob│
│          │                   │   (singleton)       │                       │
│          │                   └─────────────────────┘                       │
│          │                                                                  │
│          │                   ┌─────────────────────┐                       │
│          │                   │ AnalyzeOptionsHash  │ ◄── inline_trivial,    │
│          │                   │   (per-session)     │     simd_caps,         │
│          │                   └─────────────────────┘     is_stdlib_module   │
└──────────┼──────────────────────────────────────────────────────────────────┘
           │
           ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          FRONT-END layer                                    │
│                                                                             │
│   ┌────────────────┐                                                        │
│   │ Tokens(SrcId)  │  Query: tokenize(SourceId)                            │
│   └──────┬─────────┘                                                        │
│          │                                                                  │
│          ▼                                                                  │
│   ┌────────────────┐                                                        │
│   │ ModuleAst(MId) │  Query: parse_module(SourceId) — one AST per file     │
│   └──────┬─────────┘                                                        │
│          │                                                                  │
│          ▼                                                                  │
│   ┌──────────────────────┐                                                  │
│   │ ModuleDeclIndex(MId) │  Query: index_module_decls(ModuleId)            │
│   │  names→DefPath       │  — TypeName/FnName → stable DefPath             │
│   └──────┬───────────────┘                                                  │
└──────────┼──────────────────────────────────────────────────────────────────┘
           │
           ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          MIDDLE-END layer (sema)                            │
│                                                                             │
│   ┌────────────────────────┐                                                │
│   │ WorkspaceDefMap        │  Query: workspace_def_map()                    │
│   │  (DefPath → ItemId)    │  — aggregate of the ModuleDeclIndex            │
│   └─────────┬──────────────┘                                                │
│             │                                                               │
│   ┌─────────▼──────────────┐                                                │
│   │ ItemSignature(DefPath) │  Query: function_signature / type_signature   │
│   └─────────┬──────────────┘                                                │
│             │                                                               │
│   ┌─────────▼──────────────────┐                                            │
│   │ HirItem(DefPath)           │  Query: lower_function / lower_type        │
│   │  — function body lowered   │                                            │
│   │  — type def lowered        │                                            │
│   └─────────┬──────────────────┘                                            │
│             │                                                               │
│             ├──► check_function_ownership(DefPath) ──┐                      │
│             ├──► check_function_flow(DefPath) ───────┤                      │
│             ├──► check_function_exceptions(DefPath) ─┤  6 checks            │
│             ├──► check_function_return_type ────────┤  function-local      │
│             ├──► check_function_range ──────────────┤                      │
│             ├──► check_function_double_await ───────┘                      │
│             │                                                               │
│             ├──► transform_function_pre(DefPath)  ── const_fold, escape,…   │
│             │                                                               │
│             ├──► analyze_function_local(DefPath) ── purity, termination,    │
│             │                                       tail_call, arena_usage, │
│             │                                       ctor_init, loop_shape,  │
│             │                                       param_abi_attrs,        │
│             │                                       inline_decision,        │
│             │                                       main_signature          │
│             │                                                               │
│             ├──► transform_function_post(DefPath) ── inline_trivial(*),    │
│             │                                        dce, strength_reduce,  │
│             │                                        slot_class,…          │
│             │                                                               │
│             ▼                                                               │
│   ┌────────────────────────┐                                                │
│   │ MayThrowSet(workspace) │  Query: may_throw_set() — global fixpoint      │
│   │  Set<DefPath>          │                                                │
│   └────────────┬───────────┘                                                │
│                │                                                            │
│   ┌────────────▼──────────────┐                                             │
│   │ FinalHirFunction(DefPath) │  Query: final_hir_function(path)            │
│   │  body + all stamps        │  — combines HirItem + analyses + transforms │
│   └────────────┬──────────────┘                                             │
│                │                                                            │
│   ┌────────────▼──────────────┐                                             │
│   │ FinalHirProgram(ws)       │  Query: final_hir_program(workspace)        │
│   │  aggregate of FinalHirFn  │  — assembly view, little computation of its │
│   │                           │    own                                      │
│   └────────────┬──────────────┘                                             │
└────────────────┼─────────────────────────────────────────────────────────────┘
                 │
                 ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          BACK-END layer (codegen)                           │
│                                                                             │
│   ┌──────────────────────────┐                                              │
│   │ LlvmTypeLayout(DefPath)  │  Query: type_layout — for HirTypeDef         │
│   └─────────────┬────────────┘                                              │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ LlvmFnSignature(DefPath)    │  Query: declare_function_signature        │
│   └─────────────┬───────────────┘                                           │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ LlvmFnBitcode(DefPath)      │  Query: emit_function_bitcode             │
│   │  — LLVM bitcode bytes       │   (output persisted on disk)              │
│   │    of the emitted function  │                                           │
│   └─────────────┬───────────────┘                                           │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ ModuleAssembly(ws,opt)      │  Query: assemble_module                   │
│   │  — link LLVM bitcodes + opt │   (LLVM opt re-run only if the flag       │
│   │    + emit object            │    `--full-opt` or opt_level changed)     │
│   └─────────────┬───────────────┘                                           │
│                 │                                                           │
│   ┌─────────────▼───────────────┐                                           │
│   │ FinalBinary(ws,opt,target)  │  Query: link_binary — call to lld         │
│   │  — .exe/.o file on disk     │   (always run if the object changes)      │
│   └─────────────────────────────┘                                           │
└─────────────────────────────────────────────────────────────────────────────┘
```

Typed edges:

- `parent → child` means "computing `parent` first requires `child`".
- Each node `Q` records, at the time it runs, the exact list of the other queries it called. This is the **dependency edge tracking**.

### 2.3 Query system — schema

```
┌────────────────────────────────────────────────────────────────────────┐
│                          axle_db::QuerySystem                          │
│                                                                        │
│  trait Query {                                                         │
│      type Key:    Hash + Eq + Clone + Serialize + Deserialize;         │
│      type Output: Clone + Serialize + Deserialize;                     │
│      const NAME: &'static str;                                         │
│      fn fingerprint(key: &Self::Key, db: &Db) -> Fingerprint;          │
│      fn compute(key: Self::Key, db: &Db) -> Self::Output;              │
│  }                                                                     │
│                                                                        │
│  struct Db {                                                           │
│      runtime:     QueryRuntime,        // exec stack, dep tracking     │
│      cache:       QueryCache,          // memory + disk                │
│      inputs:      InputStore,          // sources + version stamps     │
│      version:     CompilerVersion,     // current stamp                │
│  }                                                                     │
│                                                                        │
│  ┌─── Lookup path : db.query::<Q>(key) ─────────────────────────────┐  │
│  │                                                                  │  │
│  │   1. push (Q, key) on the current dependency stack              │  │
│  │   2. cache.get(Q, key) ?                                        │  │
│  │      ├─ HIT (memory or disk, fingerprint unchanged)             │  │
│  │      │    └─ return the cloned Output                           │  │
│  │      ├─ MAYBE (entry found, dependencies to revalidate)         │  │
│  │      │    └─ for each recorded dep, re-query()                  │  │
│  │      │       if every dep fingerprint gives back the same value  │  │
│  │      │       the output stays valid (green)                     │  │
│  │      │       otherwise → MISS                                   │  │
│  │      └─ MISS                                                    │  │
│  │           └─ Q::compute(key, db)                                │  │
│  │              (each sub-query::query::<R>(rk) captures a dep)    │  │
│  │           └─ store (Q, key) → (output, fingerprint, deps)       │  │
│  │   3. pop the dependency stack                                    │  │
│  │   4. return output                                              │  │
│  │                                                                  │  │
│  └──────────────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────────────┘
```

### 2.4 Flow: edit → invalidation → re-query

```
   ┌──── User edit (editing foo.axle) ────┐
   │                                       │
   ▼                                       │
1. the fs watcher detects a change (notify crate)
2. the CLI invokes db.set_input::<SourceFile>(id, new_bytes)
   └─► axle_db invalidates the input "SourceFile(id)"
       ► its fingerprint changes
       ► every query that depended (directly or transitively)
         on this input passes to "MAYBE" in the cache
3. Query consumer (rebuild) asks for final_binary()
   └─► the Db walks the chain back up:
       final_binary
        └─ assemble_module
            └─ for each DefPath:
                  emit_function_bitcode(p)
                   └─ final_hir_function(p)
                       └─ ...
                           └─ parse_module(SourceId)
                               └─ tokenize(SourceId)
                                   └─ SourceFile(id) ◄── │ ← invalidated
                                                         │
   ► Each MAYBE query recomputes its fingerprint on its own inputs (which are
     results of dependent queries). If a dep changed in output (and not only in
     "input fingerprint"), the query itself is invalidated.
   ► Otherwise → green: the cached value is returned as is, even if a transitive
     dependency was touched. This is the red/green marking of rustc.
4. Only the queries really touched are recomputed.
   The final binary is relinked.
```

Concrete case: editing `fn helper()` whose body alone changes (the signature stays identical).
- `parse_module(src)` → MISS → recomputes the whole AST (file-level).
- `module_decl_index(src)` → green HIT: same set of declared names and signatures (the stable hash of the AST subtree of each declaration is unchanged except for `helper`).
- `function_signature(helper)` → green HIT.
- `function_signature(other_fns)` → green HIT.
- `hir_item(helper)` → MISS → re-lowering.
- `hir_item(other_fns)` → green HIT.
- `check_function_*(helper)` → MISS.
- `check_function_*(other_fns)` → green HIT (except those that inlined `helper`, see transitive).
- `analyze_function_local(helper)` → MISS.
- `may_throw_set(workspace)` → MAYBE: check whether the seed value for `helper` changed (throws clause / direct throw / unresolved calls). If so, re-run the worklist; if not, HIT.
- `emit_function_bitcode(helper)` → MISS.
- `emit_function_bitcode(other_fns)` → green HIT (except those with `inline_trivial(helper)` among their `transform_function_post` deps).
- `assemble_module` → MISS (at least one function changed) → re-run LLVM opt on the reassembled module.
- `link_binary` → MISS → relink.

### 2.5 Watch mode

```
┌─────────────────────────────────────────────────────────────────────┐
│ axle build --watch src/                                             │
│                                                                     │
│  ┌────────────────────────────────────────────────────────────────┐│
│  │  main_loop {                                                   ││
│  │      let db = Db::open("target/.axle-db/")?;                   ││
│  │      let mut watcher = notify::recommended_watcher(events)?;   ││
│  │      watcher.watch(src_dir, Recursive)?;                       ││
│  │                                                                ││
│  │      let mut debounce = Debouncer::new(200ms);                 ││
│  │                                                                ││
│  │      loop {                                                    ││
│  │          let evt = recv_blocking_or_timeout(events, 200ms);    ││
│  │          if let Some(evt) = evt { debounce.push(evt); }        ││
│  │          if debounce.elapsed() {                               ││
│  │              for changed_path in debounce.drain() {            ││
│  │                  let bytes = fs::read(&changed_path)?;         ││
│  │                  let sid = db.source_id_of(&changed_path)?;    ││
│  │                  db.set_input::<SourceFileQ>(sid, bytes);      ││
│  │              }                                                 ││
│  │              // Ask for the final target; the query system does ││
│  │              // all the transitive invalidation work.           ││
│  │              match db.query::<FinalBinaryQ>(target) {          ││
│  │                  Ok(_) => println!("[axle] ✓ {:.2?}", ...),    ││
│  │                  Err(es) => print_errors(&es),                 ││
│  │              }                                                 ││
│  │          }                                                     ││
│  │      }                                                         ││
│  │  }                                                             ││
│  └────────────────────────────────────────────────────────────────┘│
└─────────────────────────────────────────────────────────────────────┘
```

The 200 ms debounce is documented in `axle_common::limits::WATCH_DEBOUNCE_MS` (a constant introduced by this design, see §8; not yet present in `axle_common::limits`).

### 2.6 Proposed layout

New crate `axle_db`:

```
crates/0-base/axle_db/
├── Cargo.toml                # deps: axle_common, axle_diagnostics, serde,
│                             #       postcard, ahash, parking_lot
├── README.md                 # guide for adding queries (complete)
└── src/
    ├── lib.rs                # //! Layer: L1 — re-exports
    ├── db.rs                 # struct Db, public methods (set_input, query)
    ├── query.rs              # trait Query, type Fingerprint
    ├── runtime.rs            # QueryRuntime: exec stack, dep tracking, RAII guards
    ├── cache/
    │   ├── mod.rs
    │   ├── memory.rs         # MemoryCache: DashMap<TypeId, DashMap<KeyHash, CacheEntry>>
    │   ├── disk.rs           # DiskCache: sharded files under target/.axle-db/<query>/<keyhash>
    │   └── entry.rs          # CacheEntry { output_bytes, fingerprint, deps, generation }
    ├── inputs.rs             # InputStore: sources, version stamps, "set_input"
    ├── fingerprint.rs        # type Fingerprint = u128 (ahash-based)
    │                         # helper: SpanIgnoringHasher for AST/HIR
    ├── version.rs            # CompilerVersion stamp: env!("CARGO_PKG_VERSION") + git SHA
    │                         # + hash of the STDLIB_METADATA blob
    ├── error.rs              # type DbError
    └── tests.rs              # unit tests: trivial query, dep cycle, dirty invalidation
```

The other crates expose **groups of queries** in a dedicated submodule:

```
crates/1-frontend/axle_parser/src/queries.rs       # TokenizeQ, ParseModuleQ
crates/2-sema/axle_sema/src/queries/
    mod.rs
    decl_index.rs                       # ModuleDeclIndexQ, WorkspaceDefMapQ
    signatures.rs                       # FunctionSignatureQ, TypeSignatureQ
    hir.rs                              # HirItemQ
    checks.rs                           # CheckOwnershipQ, CheckFlowQ, …
    transforms.rs                       # TransformPreQ, TransformPostQ
    analysis_local.rs                   # AnalyzePurityQ, AnalyzeTailCallQ, …
    analysis_global.rs                  # MayThrowSetQ
    final_hir.rs                        # FinalHirFunctionQ, FinalHirProgramQ
crates/3-codegen/axle_codegen/src/queries/
    mod.rs
    types.rs                            # LlvmTypeLayoutQ
    fns.rs                              # LlvmFnSignatureQ, LlvmFnBitcodeQ
    assemble.rs                         # ModuleAssemblyQ
    link.rs                             # FinalBinaryQ
```

No god-file. One major query = one file (a submodule if it is complex).

### 2.7 Salsa or in-house — the decision and its justification

**Recommendation: in-house, minimal scope, ~600 lines.** Detailed justification in §7.1. Summary:

- `salsa` 0.x is in maintenance, `salsa-2022` is not stable. The `#[salsa::tracked]` macro imposes constraints on the shape of the structs (notably the `'db` lifetime, present everywhere) that rub against the *plain data* philosophy of `axle_hir`. Adopting salsa = imposing a `'db` lifetime on all of the HIR.
- CONV-021 forbids `unwrap` in production. Salsa chains `cycle::recover` to the macro and `expect` inside it — not compatible.
- The incremental scope of Axle is bounded: ~15 major queries in total. The complexity of an in-house implementation stays **sub-linear** compared with the cost of reviewing each salsa query's conformance with the layer rules R-01…R-09.
- The absence of salsa also allows a trivial format-stable serialiser without the salsa tooling (which is not designed for cross-version disk persistence).

---
## §3. Algorithmic plan

> **State (checked 2026-11-29).** §3 describes the intended query system. Of the names it relies on, `AnalyzeOptions` (`crates/2-sema/axle_sema/src/hir_builder/api.rs:49`), `TransformsToggle` (`hir_passes/pipeline.rs:25`) and the error code `E0014` exist; `DbError`, `StableHash`, `StableHasher`, `OPTIONS_SCHEMA_VERSION` and `CACHE_MAGIC` do not; `RUNTIME_METADATA` does (`crates/4-runtime/axle_runtime/src/embedded.rs:31`). The git SHA that §3.8 folds into the version is already injected at build time by `crates/6-tools/axle_cli/build.rs:43` (`git rev-parse --short=7 HEAD`).

### 3.1 Call tree — edit of a user file

```
db.query::<FinalBinaryQ>(target_spec)
  └── db.query::<ModuleAssemblyQ>(workspace_id, opt_level, target_spec)
        ├── db.query::<LlvmTypeLayoutQ>(def_path)            for each TypeDef in workspace
        │     └── db.query::<TypeSignatureQ>(def_path)
        │            └── db.query::<HirItemQ>(def_path)
        │                   └── db.query::<ModuleAstQ>(src_id)
        │                          └── db.query::<TokenizeQ>(src_id)
        │                                 └── db.input::<SourceFileQ>(src_id)
        │
        ├── db.query::<LlvmFnSignatureQ>(def_path)           for each FunctionDef
        │     └── db.query::<FunctionSignatureQ>(def_path)
        │            └── db.query::<HirItemQ>(def_path)       (signature side)
        │
        └── db.query::<LlvmFnBitcodeQ>(def_path)              for each FunctionDef
              └── db.query::<FinalHirFunctionQ>(def_path)
                    ├── db.query::<HirItemQ>(def_path)
                    ├── db.query::<TransformPreQ>(def_path)
                    │     └── db.query::<HirItemQ>(def_path)
                    ├── db.query::<CheckOwnershipQ>(def_path)
                    │     └── db.query::<TransformPreQ>(def_path)
                    ├── db.query::<CheckFlowQ>(def_path)
                    │     └── db.query::<TransformPreQ>(def_path)
                    ├── db.query::<CheckExceptionQ>(def_path)
                    │     ├── db.query::<TransformPreQ>(def_path)
                    │     └── db.query::<FunctionSignatureQ>(callee)  for each callee
                    ├── db.query::<CheckReturnTypeQ>(def_path)
                    ├── db.query::<CheckRangeQ>(def_path)
                    ├── db.query::<CheckDoubleAwaitQ>(def_path)
                    ├── db.query::<CheckUnsupportedQ>(def_path)
                    ├── db.query::<TransformPostQ>(def_path)
                    │     ├── db.query::<TransformPreQ>(def_path)
                    │     ├── inline_trivial: db.query::<HirItemQ>(callee)
                    │     │                   db.query::<AnalyzeInlineDecisionQ>(callee)
                    │     │   ← the only deps that break function-locality
                    │     └── (dce, strength_reduce, slot_class purely local)
                    ├── db.query::<AnalyzePurityQ>(def_path)
                    │     └── db.query::<TransformPostQ>(def_path)
                    ├── db.query::<AnalyzeTerminationQ>(def_path)
                    ├── db.query::<AnalyzeTailCallQ>(def_path)
                    ├── db.query::<AnalyzeArenaUsageQ>(def_path)
                    ├── db.query::<AnalyzeLoopShapeQ>(def_path)
                    ├── db.query::<AnalyzeParamAbiAttrsQ>(def_path)
                    ├── db.query::<AnalyzeInlineDecisionQ>(def_path)
                    ├── db.query::<AnalyzeMainSignatureQ>(def_path)
                    ├── (ctor_init: for the classes, a separate query per TypeDef)
                    └── db.query::<MayThrowSetQ>(workspace_id)
                          ├── db.query::<MayThrowSeedQ>(def_path)   for each fn
                          │     └── db.query::<HirItemQ>(def_path)
                          └── db.query::<CallGraphQ>(workspace_id)
                                └── db.query::<HirItemQ>(def_path)  for each fn
```

### 3.2 Key queries — one card per query

For each major query: `R` = key, `Pre` = preconditions / deps, `Post` = what is computed, **Fingerprint inputs** = what determines whether the cache is valid, **Cache key** = the storage hash key, **Recorded dependencies** = the queries this query may call through the runtime (which become edges of the dep graph).

#### 3.2.1 `TokenizeQ`

- **R**: `SourceId` (a `u32` newtype, but content-addressed via `InputStore`).
- **Pre**: `InputStore::source(src_id)` must return Some(bytes).
- **Post**: `Result<Vec<SpannedToken>, Vec<LexError>>`.
- **Fingerprint inputs**: `hash(bytes)` (already supplied by `InputStore`).
- **Cache key**: `("tokenize", src_id)`.
- **Recorded dependencies**: `SourceFile(src_id)`.

#### 3.2.2 `ParseModuleQ`

- **R**: `SourceId`.
- **Pre**: `TokenizeQ(src_id)` succeeds.
- **Post**: `Result<axle_ast::Program, Vec<ParseError>>`.
- **Fingerprint inputs**: `hash(tokens)` (the tokens carry the Spans, which are ignored through a dedicated hasher — see §3.5).
- **Cache key**: `("parse_module", src_id)`.
- **Recorded dependencies**: `TokenizeQ(src_id)`.

#### 3.2.3 `ModuleDeclIndexQ`

- **R**: `SourceId` (equivalent to `ModuleId` in the single-file world).
- **Pre**: `ParseModuleQ(src_id)` succeeds.
- **Post**: `ModuleDeclIndex { types: Vec<(DefPath, TypeDeclShape)>, functions: Vec<(DefPath, FunctionDeclShape)>, globals: Vec<(DefPath, GlobalShape)> }` where `*Shape` is a light hash (name + visibility + arity) sufficient for cross-function lookups.
- **Fingerprint inputs**: hash of each `Declaration` of the `Program`, **excluding the bodies** of the functions (the decl-index must not be invalidated when only one body changes).
- **Cache key**: `("module_decl_index", src_id)`.
- **Recorded dependencies**: `ParseModuleQ(src_id)`.

This query is crucial: it isolates what the module *exposes* (its "surface") from what is *implemented* (the bodies). A change of body leaves the decl-index identical → all the cross-function queries that depend only on the signature are preserved.

#### 3.2.4 `WorkspaceDefMapQ`

- **R**: `WorkspaceId` (single file ⇒ trivial; multi-file ⇒ list of the `SourceId`s).
- **Pre**: `ModuleDeclIndexQ` for each `SourceId` of the workspace.
- **Post**: `WorkspaceDefMap { def_path_to_item: HashMap<DefPath, ItemId>, errors: Vec<E0003_duplicate> }`.
- **Fingerprint inputs**: aggregated hash of the decl-indexes (the order of the sources is canonicalised).
- **Cache key**: `("workspace_def_map", ws_id)`.
- **Dependencies**: all the `ModuleDeclIndexQ`.

#### 3.2.5 `FunctionSignatureQ`

- **R**: `DefPath` (stable string-like, e.g. `"main"`, `"helper"`, `"Foo::bar"`).
- **Pre**: `WorkspaceDefMapQ` (to resolve the named types in the signature) + `ParseModuleQ` of the containing module.
- **Post**: `Result<FunctionSignature, Vec<SemErr>>` where `FunctionSignature = { params: Vec<(String, HirType)>, return_type: HirType, throws: Vec<HirType>, ownership_kind, ... }`.
- **Fingerprint inputs**: hash of the AST subtree of the function declaration (without the body).
- **Cache key**: `("function_signature", def_path)`.
- **Recorded dependencies**: `WorkspaceDefMapQ`, `ParseModuleQ` (but at fine granularity, see the note).

> **Important note.** So that `FunctionSignatureQ(helper)` is not invalidated at each edit in the module, the recorded dependency must be **finer** than `ParseModuleQ(src_id)`. One solution: expose an intermediate query `function_ast_node(def_path) -> &FunctionDecl` memoised by `(def_path, body_hash + sig_hash)`; the signature then depends on `sig_hash` only.

#### 3.2.6 `HirItemQ` (the heart of the system)

- **R**: `DefPath`.
- **Pre**: `WorkspaceDefMapQ` + `FunctionSignatureQ` for the callees (resolution of the named types) + `ParseModuleQ` of the module.
- **Post**: `Result<HirItem, Vec<SemErr>>` where `HirItem` is either a `HirFunction` (with its lowered body) or a `HirTypeDef`.
- **Fingerprint inputs**: hash of the AST subtree of the item (body + signature) + hash of the `WorkspaceDefMapQ` output (visible keys) + hash of `AnalyzeOptionsHash` (notably `is_stdlib_module`).
- **Cache key**: `("hir_item", def_path)`.
- **Recorded dependencies**: `WorkspaceDefMapQ`, `FunctionSignatureQ(callee)` for each callee, `ParseModuleQ`.

#### 3.2.7 Checks (6 queries, all function-local)

- **R**: `DefPath`.
- **Pre**: `HirItemQ(def_path)` + for `CheckExceptionQ` only: `FunctionSignatureQ(callee)` for each callee.
- **Post**: `Vec<SemanticError>` (may be empty).
- **Fingerprint inputs**: hash of `HirItemQ.output` (the HIR of the item).
- **Cache key**: `("check_X", def_path)`.

#### 3.2.8 `TransformPreQ`

- **R**: `DefPath`.
- **Pre**: `HirItemQ(def_path)`.
- **Post**: `HirFunction` (transformed) — the function after `const_fold + peephole + abs_idiom + array_idioms + escape::promote_stack_allocations`.
- **Fingerprint inputs**: hash of the initial HIR + hash of the `TransformsToggle` extracted from `AnalyzeOptions`.
- **Cache key**: `("transform_pre", def_path)`.

#### 3.2.9 Local analyses (8 queries)

- **R**: `DefPath`.
- **Pre**: `TransformPostQ(def_path)` (except `param_abi_attrs`, which needs only the signature; except `inline_decision`, which may run before `TransformPostQ`).
- **Post**: the specific type of each analysis (`PurityInfo`, `TerminationInfo`, `bool` for `inline_decision`, etc.).
- **Fingerprint inputs**: hash of `TransformPostQ.output`.
- **Cache key**: `("analyze_X", def_path)`.

> **Ordering pre-check / post-check.** The documented contract (`.claude/docs/sema/pipeline/overview.md`) requires that `inline_trivial` runs after the blocking checks. In the query system, the ordering is no longer imposed by an orchestration; it is imposed by the **dependency chain**: `TransformPostQ(p) → depends on → CheckOwnershipQ(p), CheckFlowQ(p), …`. If a user asks directly for `LlvmFnBitcodeQ(p)`, the runtime computes `FinalHirFunctionQ → TransformPostQ → CheckOwnershipQ → TransformPreQ → HirItemQ`, in that direction. The ordering is therefore *guaranteed by the structure of the dep graph*, not by an orchestrator.

#### 3.2.10 `MayThrowSetQ` (global fixpoint)

- **R**: `WorkspaceId`.
- **Pre**: `MayThrowSeedQ(p)` for each `p` of the workspace + `CallGraphQ(ws)`.
- **Post**: `MayThrowSet { fns: HashSet<DefPath> }`.
- **Fingerprint inputs**: aggregated hash of the seeds + hash of the call graph.
- **Cache key**: `("may_throw_set", ws_id)`.
- **Recorded dependencies**: all the `MayThrowSeedQ`, `CallGraphQ`.

See §3.4 for the algorithm of fixpoint incrementality.

#### 3.2.11 `FinalHirFunctionQ`

- **R**: `DefPath`.
- **Pre**: `TransformPostQ(p)` + all the local analyses + `MayThrowSetQ(ws)`.
- **Post**: `FinalHirFunction = { body: HirFunction, may_throw: bool, purity: PurityInfo, ... }` — an immutable assembly consumed by codegen.
- **Fingerprint inputs**: hash of the outputs of the deps.
- **Cache key**: `("final_hir_function", def_path)`.

#### 3.2.12 `LlvmFnBitcodeQ`

- **R**: `DefPath`.
- **Pre**: `FinalHirFunctionQ(p)` + `LlvmFnSignatureQ(callee)` for each callee + `LlvmTypeLayoutQ(td)` for each type touched.
- **Post**: `Result<Vec<u8>, Vec<CodegenError>>` (LLVM bitcode bytes of the function emitted into an isolated mini-module).
- **Fingerprint inputs**: hash of `FinalHirFunctionQ.output` + hash of the `LlvmFnSignatureQ` deps + hash of the `LlvmTypeLayoutQ` deps + hash of `CompilerVersion`.
- **Cache key**: `("llvm_fn_bitcode", def_path, compiler_version)`.

> **Codegen note.** Today `emit_body` mutates the global `mcg.module` (`hir_codegen/ctx/module_cg.rs` holds the `module` field). For function-level incrementality, one must isolate the emission of a function in a dedicated **temporary LLVM module**, then serialise it to bitcode. When assembling, the bitcodes are `link`ed into a single module via `inkwell` / `llvm::Linker`. Details in §4.

#### 3.2.13 `ModuleAssemblyQ`

- **R**: `(WorkspaceId, OptLevel, TargetSpec)`.
- **Pre**: `LlvmFnBitcodeQ(p)` for each function + LLVM opt over the reassembled module.
- **Post**: `Result<Vec<u8>, Vec<CodegenError>>` (object file bytes).
- **Fingerprint inputs**: aggregated hash of the bitcodes + opt_level + target.
- **Cache key**: `("module_assembly", ws_id, opt_level, target)`.

#### 3.2.14 `FinalBinaryQ`

- **R**: `(WorkspaceId, OptLevel, TargetSpec, OutputPath)`.
- **Pre**: `ModuleAssemblyQ`.
- **Post**: `Result<(), Vec<CodegenError>>` (side effect: binary written to disk).
- **Fingerprint inputs**: hash of the object + hash of the runtime/stdlib libs.
- **Cache key**: `("final_binary", ws_id, opt_level, target, output_path)`.

### 3.3 Invalidation algorithm — red/green marking + hash-based

A hybrid in the rustc style. Detail:

1. **Inputs have a fingerprint** stored in `InputStore`. When `db.set_input::<SourceFileQ>(src_id, bytes)` is called, the `InputStore` computes `Fingerprint = ahash128(bytes)` and stores it. The **global generation** of the Db is incremented.

2. **Each cache entry** stores:
   - `output_bytes` (serialised)
   - `result_fingerprint = ahash128(output_bytes)` — used by the **dependants** to decide whether their own cache stays valid
   - `deps: Vec<DepEdge>` where `DepEdge = (query_name, key_hash, result_fingerprint_at_call_time)`
   - `generation: u64` — the generation at which this entry was last validated (green)

3. **Lookup `query::<Q>(key)`**:
   - If `entry.generation == db.current_generation` → return the cached value (already checked in this tick).
   - Otherwise, check each `DepEdge`:
     - If the dep is an input (`SourceFile`, `CompilerVersion`, `AnalyzeOptions`), compare its current fingerprint with the one stored in the edge. Different → the entry is **red**, recompute.
     - If the dep is another query, do a recursive lookup: `dep_value_fingerprint = db.query::<DepQ>(dep_key).map(fingerprint)`. If equal to the fingerprint stored in the edge → this dep is **green**; otherwise **red** → recompute.
   - If all the deps are green: `entry.generation = db.current_generation` and return the cached value (early exit even if a transitive dep was recomputed — this is the rustc principle).
   - Otherwise: `Q::compute(key, db)` runs, the new result is stored, and **its `result_fingerprint` is compared with the old one**. If equal → **the query is green despite the recomputation**: the dependent queries stay green (early cut).

This is exactly the **truncated re-execution** of rustc: one may recompute a lot, but if the output is identical, the dependants are not invalidated.

### 3.4 Cycles and fixpoints

#### 3.4.1 Cycles

The query system **does not allow cycles** by default. Detection: `QueryRuntime` maintains an `exec_stack: Vec<(query_name, key_hash)>`; at each `query::<Q>(key)`, the absence of duplicates is checked. On a cycle → `DbError::Cycle { path: Vec<...> }` (no panic).

Does the Axle pipeline have legitimate cycles? On my reading, no:
- `HirItemQ` depends on `WorkspaceDefMapQ` (signatures only) and on `FunctionSignatureQ(callee)`, which does not depend on the body of the caller.
- `MayThrowSetQ` is a fixpoint resolved **inside a query** (worklist algorithm) — not a cycle at the level of the dep graph.

#### 3.4.2 Fixpoints (global analyses)

The `may_throw` case:

```
MayThrowSetQ(ws) :
    1. seeds = ∪ { MayThrowSeedQ(p) for p in ws.functions }
       // MayThrowSeedQ(p) is function-local and memoised!
       // It returns true if the fn has a `throws T` clause, a direct `throw`,
       // or a call to an unresolved target (native, lambda, import, builtin).
    2. call_graph = CallGraphQ(ws)
       // memoised: an edge u→v for each static call from u to v
    3. result = seeds.clone()  // tainted set
    4. worklist = VecDeque::from_iter(seeds)
    5. while let Some(p) = worklist.pop_front() :
          for caller in call_graph.callers_of(p) :
              if result.insert(caller).is_new :
                  worklist.push_back(caller)
    6. return result
```

Incrementality:

- If **seeds** + **call_graph** are unchanged (all deps green), the result is cached and returned at once.
- If a seed changes (e.g. `helper` no longer has a `throw`): `MayThrowSeedQ(helper)` red → `MayThrowSetQ` red → **complete** recomputation of the fixpoint. Cost O(N+E). Acceptable because O(N) stays sub-linear in edits.

**Possible optimisation (step 6 of the implementation plan)**: store not only the aggregated result but also an *incremental delta* — which allows, when a single seed changes, to re-run the worklist only from that seed. But: the complexity of the initial worklist is already O(N+E), and incrementality only gains a constant factor. To be considered if a benchmark justifies it. For the first iteration, **full recomputation of the fixpoint** is sufficient.

### 3.5 Fingerprinting — stable hash ignoring the Spans

Three families:

1. **`InputFingerprint`** over the raw bytes: `ahash128(bytes)`. Cheap, ~3 GB/s on x86-64.

2. **`StructuralFingerprint`** over AST/HIR: a `StableHash` trait is derived that explicitly ignores the `Span`, `SourceId` fields and some metadata. Implementation via a `#[derive(StableHash)]` macro similar to `Hash`, but with `#[stable_hash(skip)]` on the fields to ignore.

   ```rust
   // axle_ast/src/expression.rs
   #[derive(Debug, Clone, StableHash)]
   pub struct Expression {
       pub kind: ExpressionKind,
       #[stable_hash(skip)]
       pub span: Span,
       #[stable_hash(skip)]
       pub id: NodeId,
   }
   ```

   `Span` and `NodeId` are skipped because (a) `Span` changes with any reformatting, (b) `NodeId` is allocated non-deterministically by the parser (monotonic counter). The example is illustrative: `NodeId` is not a type of `axle_ast` today, and `StableHash` does not exist yet.

3. **`OutputFingerprint`** over the serialised outputs: `ahash128(serialized_bytes)`. Trivial.

Centralised helper in `axle_db/src/fingerprint.rs` (not yet present):

```rust
pub fn fingerprint_of<T: StableHash>(v: &T) -> Fingerprint {
    let mut h = StableHasher::new();
    v.stable_hash(&mut h);
    Fingerprint(h.finish_u128())
}
```

### 3.6 Incremental error handling

Principle: **each query caches its errors as part of its output**. No global "side bin" of errors.

- `HirItemQ` returns `Result<HirFunction, Vec<SemErr>>`; cached as such.
- If a function has a typing error: the error is in the cache. As long as the function is not re-edited, the cached error is returned without recomputation.
- Editing another function → that function is re-evaluated; the broken function stays broken in the cache.
- At the final aggregation (`compile_emit_with_opts`), the errors of all the queries called are collected and sorted by `(span.start, code)` (preserving the current sort).

Benefit: the error does not pollute the rebuild. The compiler exits *quickly* on an edit that does not touch the broken function.

**Edge case**: an error can be *cross-function* (e.g. `E0014 Type not found` if a type ceased to exist). These errors are in `WorkspaceDefMapQ` (already queried) or in `HirItemQ`, which depends on `FunctionSignatureQ(callee)` → if the callee's signature changed, `HirItemQ(caller)` is invalidated correctly by the red/green marking. So nothing special to do: the dep graph does the invalidation.

### 3.7 Pathological cases

| Case | Answer |
|---|---|
| **Renaming a file** | CLI/watch side: one observes a `Rename(old, new)` event. `Db` side: `set_input::<SourceFileQ>(new_src_id, bytes); remove_input(old_src_id)`. `WorkspaceDefMapQ` is invalidated → recomputed. All the queries depending on the old `SourceFileQ` (an input) become red. The rebuild works by construction. |
| **Deleting a file** | `remove_input(src_id)`. If a function of the workspace called a deleted function → error `E0014` at resolution → cached in `HirItemQ(caller)`. The rebuild produces the same error. |
| **Adding a file** | `set_input::<SourceFileQ>(new_src_id, bytes)` + `Db::add_source_to_workspace(ws, src_id)`. `WorkspaceDefMapQ` invalidated. The existing queries not depending on this file stay green — those calling a newly declared function benefit automatically (resolution `Named { "x" }` → finds the new declaration via the recomputed `WorkspaceDefMapQ`). |
| **Change of `AnalyzeOptions`** | `AnalyzeOptions` is exposed as an **input of the Db**. Any query that reads it records the dep. Change → correct transitive invalidation. Important: `is_stdlib_module` and `inline_trivial` must appear there; `simd_capabilities` too (it affects the resolution of `@vectorize`). (`AnalyzeOptions` today has the fields `trivial_inlining` and `simd_capabilities`, `api.rs:44-86`.) |
| **Change of the compiler** | `CompilerVersion` is an input. Its value = `env!("CARGO_PKG_VERSION") + git_sha_at_build_time + hash(STDLIB_METADATA) + hash(RUNTIME_METADATA)`. Any change of one of these factors invalidates **all** the queries (each query has the `CompilerVersion` dep recorded). See §3.8 for the mechanism that eliminates the cache at start-up. |
| **Change of `target`** (cross-compile) | The `target` affects only `LlvmFnBitcodeQ`, `ModuleAssemblyQ`, `FinalBinaryQ` (keys `(*, *, target)`). The sema queries are independent — except `simd_capabilities`, which depends on the target (see above). The sema queries are therefore invalidated only if `simd_capabilities` changes. |
| **Build without cache (`AXLE_DB_DISABLED=1`)** | The `Db` is instantiated in passthrough mode: each `query::<Q>(key)` calls `Q::compute(key, db)` directly, with no cache lookup and no persistence. Guarantees a deterministic CI reproducibility: a full-rebuild produces byte-for-byte the same output. See §6.2 invariants. |
| **Corrupted cache** | At start-up, `Db::open(path)` validates the signature of the header file (`CACHE_MAGIC` + version). Mismatch → silent discard and start empty. No panic — the user can keep compiling. Warning logged on stderr. |
| **Disk full during write** | `Db::flush()` propagates the `io::Error` as `DbError::Persistence(io::Error)`. The CLI shows a warning ("incremental cache not persisted: <msg>") but the current build succeeds (the in-memory caches remain valid for the session). |
| **Concurrent launch (two simultaneous `axle build`)** | Lock file `target/.axle-db/.lock` taken at `Db::open`. If another process holds it, the build automatically opts out to passthrough mode (full rebuild) with a warning. No blocking: one does not wait. |

### 3.8 Version stamp and cache purge

```
CompilerVersion = ahash128(concat(
    env!("CARGO_PKG_VERSION"),
    git_sha,             // injected at build time via build.rs
    STDLIB_METADATA,     // the embedded bytes
    RUNTIME_METADATA,    // idem
    OPTIONS_SCHEMA_VERSION, // manual bump if the shape of AnalyzeOptions changes
))
```

Status of the terms: `CARGO_PKG_VERSION` and the git SHA are available (`axle_cli/build.rs:43`); `STDLIB_METADATA` and `RUNTIME_METADATA` are embedded (`axle_stdlib/src/lib.rs`, `axle_runtime/src/embedded.rs:31`); `OPTIONS_SCHEMA_VERSION` is not defined in the tree.

At `Db::open(path)`, the header on disk encodes the `CompilerVersion` that wrote the cache. Mismatch → discard. This is cheap: a single check at start-up before any lookup.

### 3.9 Cross-process serialisation

Chosen format: **`postcard`** (see §7.2 for the comparison). Characteristics:
- compact (varints, no duplicated schema),
- no runtime reflection,
- `no_std`-compatible (useful if `axle_db` is packaged in constrained contexts),
- **stable** format between versions of the same crate, **not stable** between `serde` major versions.

Our safeguard: the `CompilerVersion` stamp; any change of the `serde` major also bumps the `CARGO_PKG_VERSION` of `axle_db` through cargo, which is part of the stamp. (`postcard` is not a dependency of any crate today.)

Serialisation per entry:

```
[cache_entry_v1] {
    output_kind: u8,           // discriminating tag
    output_bytes: Vec<u8>,     // postcard::to_allocvec(output)
    result_fingerprint: u128,
    deps: Vec<DepEdge>,
    last_validated_generation: u64,
}
```

The `output_kind` allows axle_db to identify the query by its constant `NAME`. Postcard is itself self-delimiting through the varints — a malformed format produces a `DeserializeError`, handled as a cache miss, not a crash.

**Lazy** serialisation: only the entries actually queried are loaded from disk. No scan of the whole `target/.axle-db/` at start-up.

---
## §4. Identified blockers

Exhaustive list of the **prerequisite** refactors to introduce before starting the query system. Each blocker = one separate ticket. **No implementation here**; only the scope, the complexity and the dependencies.

> **State (checked 2026-11-29).** Each blocker carries a **State** line: its verdict against the tree and the ledger entry that tracks it. The numbering runs B-01 to B-09, then B-11 and B-12: there is no B-10 in this document. Summary in "Limits / Uncabled".

### B-01 — Stability of `FunctionId` / `TypeId` across edits

- **Description.** Today `FunctionId(N)` is allocated as `program.functions.len() == N` at the time of the push. On an edit that removes / adds a function in the source, all the following IDs shift.
- **Proposed refactor.** Introduce `DefPath` (newtype over `String` or `SmolStr`) as the **stable identifier across edits**. `DefPath = "module::sub::item_name"`, or `"ClassName::method_name"` for methods. Maintain an `IdResolver { def_path_to_function_id: HashMap<DefPath, FunctionId>, def_path_to_type_id: HashMap<DefPath, TypeId> }` rebuilt at each session from the decl-index queries. `FunctionId.0` remains an *intra-session* index into the `Vec<HirFunction>`, but it stops being the *cache* identifier — the cache key is the `DefPath`.
- **Scope.** `axle_hir/src/ids.rs` (adding `DefPath`), `axle_sema/src/hir_builder/tables/mod.rs` (`IdTable` rebuilt rather than static), `axle_sema/src/hir_builder/passes/preregister_ids.rs` (routes through `DefPath`).
- **Complexity.** M (1-5 days).
- **Dependencies.** None. Independent prerequisite.
- **State (2026-11-29): OPEN, not started.** `DefPath` does not exist in `axle_hir`; `preregister_ids` still pushes the placeholder with `ctx.program.push_function` (`hir_builder/passes/preregister_ids.rs:50-67`), so the id is still the vector length. Ledger: §15.2 (the per-`FunctionId` item of its "Reste" list) and the sub-item "Stable `FunctionId`s across edits" of `lsp-roadmap.md` §5.

### B-02 — Strict boundaries around `LowerCtx`

- **Description.** `LowerCtx` is already partitioned into five clusters (`opts`, `crate_ctx`, `fn_ctx`, `generics`, `synthesis_guards`) around the `HirProgram` being built, the error sink, the `NamingCache` and the `node_ids` allocator. However, each lowering function still takes `&mut LowerCtx` as a whole, and therefore the `HirProgram` of the entire program. The query system wants strict boundaries: the *function* query operates on a `FunctionCtx<'p>` that does not touch the state of other functions.
- **Proposed refactor.** `ProgramCtx` + `ExprCtx<'f>`, with a borrow hierarchy. The per-function half is already extracted — `LowerCtx.fn_ctx: FunctionCtx` — so the rest of the split is the program / expression sharing.
- **Scope.** `axle_sema/src/hir_builder/ctx/{lower_ctx,function_ctx,snapshot}.rs` + all the call sites (passes, transforms, checks).
- **Complexity.** L (1-2 weeks).
- **Dependencies.** Independent prerequisite. Can be done in parallel with B-01.
- **State (2026-11-29): OPEN, partly prepared.** The five clusters are in place (`lower_ctx.rs:35-75`, with `fn_ctx: FunctionCtx` at `:100`). `ProgramCtx` and `ExprCtx` do not exist (no match in `hir_builder`). Ledger: §976 (`refactor.md`), the entry for this split.

### B-03 — Function-local allocation of `HirNodeId`

- **Description.** Today the `LowerCtx.node_ids` allocator is global to the `Program`. For per-function memoisation, each `lower_function(p)` must open a counter from 0 and store the HIR with IDs *local* to the function. The aggregation at the level of `FinalHirProgramQ` re-maps to a global ID (or simply extends the IDs to `(FunctionId, LocalHirNodeId)` for cross-function uses such as `tail_call_sites`, which lives on `HirProgram`).
- **Proposed refactor.** Introduce `HirNodeId = (FunctionId, u32)` instead of `HirNodeId(u32)`, **or** keep `u32` but stop using it as a cross-function key — all the maps `HashMap<HirNodeId, *>` on `HirProgram` become `HashMap<(FunctionId, u32), *>`. Preference: compact, keep `HirNodeId(u32)` but reset the counter to 0 per function (and always index the cross-function maps by `(FunctionId, HirNodeId)`).
- **Scope.** `axle_hir/src/ids.rs`, `axle_hir/src/program/hir_program.rs` (the tables keyed by `HirNodeId`: `cold_if_arms`, `nonneg_values`, `discharged_faults` and `call_interface_facts` are `pub` fields of `hir_program.rs` today; `tail_call_sites`, `inlined_ctor_sites`, `div_guard_safe`, `loop_invariant_divisors` and `assume_suppressed` name no field of `HirProgram` in the tree, so the list is re-derived from `hir_program.rs` before the refactor), `axle_sema/src/hir_builder/ctx/snapshot.rs`, `inline_trivial`.
- **Complexity.** M (1-5 days).
- **Dependencies.** Independent prerequisite.
- **State (2026-11-29): OPEN.** The counter is still global: `LowerCtx::alloc_hir_node_id` (`hir_builder/ctx/snapshot.rs:34-44`) and `HirProgram::set_node_id_watermark` (`axle_hir/src/program/mint/node_id_alloc.rs:77-89`), which the `high-water mark` is written back through. The per-table `HirNodeId` keys that the proposal would retype are tracked by §32 (`HirProgram` annex tables, `refactor.md`). Ledger: §32 and §975 (with B-04).

### B-04 — Content-addressed `StringId`

- **Description.** Today `program.intern_string(s)` returns a sequential `StringId(N)`. To cache per function and reconstitute the program, two functions that intern the same string must receive the same ID — otherwise the final reassembly re-interns everything and breaks idempotence.
- **Proposed refactor.** `StringId = u32` stays, but the interning table **lives on the `Db`** rather than on `HirProgram`. A query `intern_string(bytes) -> StringId` memoised by `bytes` (hence content-addressed). The final `HirProgram` rebuilds its table from the queries.
- **Simpler alternative.** Keep `program.strings`, but the rebuild takes as input the list of strings of all the `LlvmFnBitcodeQ` outputs and deduplicates. Less invasive.
- **Scope.** `axle_hir/src/program/mod.rs` (`intern_string`, `strings` and its index; the method is in `program/doors.rs`).
- **Complexity.** S (≤ 1 day) for the alternative.
- **Dependencies.** Independent prerequisite.
- **State (2026-11-29): OPEN.** `HirProgram::intern_string` is still on the program (`axle_hir/src/program/doors.rs`, with `string_index`). Ledger: §975.

### B-05 — Function-isolated codegen emission

- **Description.** Today `emit_body(self, i, f)` mutates the global `mcg.module`. To cache the bitcode per function, the emission must be isolated: one fresh LLVM `Module` per function.
- **Proposed refactor.** Restructure `ProgramCodegen::compile`: pass 1 (decl_types) and pass 2 (declare functions) stay global (they are fast); pass 3 (emit_body) emits **into a fresh LLVM submodule per function**, serialises it to bitcode, and persists it. A final "assemble" step links the bitcodes into a single `Module` via `inkwell::Module::link_in_module`.
- **LLVM/inkwell hint.** The "thinLTO" pattern of Clang/LLVM does exactly this. `llvm::Linker` is exposed through `inkwell::module::Module::link_in_module` (inkwell 0.9+; the workspace pins inkwell 0.10 today, `Cargo.toml:79`).
- **Caveat.** The globals (string literals, arena thread-locals, cstring cache, etc.) must be shared. Solution: pre-declare them in a *header module* before emitting the functions, and each function re-imports it when `link_in_module`-ed.
- **Scope.** `axle_codegen/src/hir_codegen/{mod, ctx/program_codegen, functions/{declare,emit_body}}.rs`.
- **Complexity.** L (1-2 weeks). This is the most invasive one.
- **Dependencies.** Ideally B-01 done before (otherwise the mapping of the global FunctionId to the submodule is unstable).
- **State (2026-11-29): PARTLY DONE at unit granularity, OPEN at function granularity.** The codegen split already exists: `axle_codegen/src/units.rs` (`plan`, longest-processing-time-first over the stamped `expanded_size`), `compiler/parallel.rs` (`emit_units`: one LLVM `Context` and one object file per unit, on its own thread), and the `--codegen-units N` flag (`cli_args.rs:173-174`). Per-function isolation, per-function bitcode and the header module are not built: `emit_body` still writes into the unit's `ModuleCg`. Bitcode-level merging already has a precedent: the stdlib bitcode is folded into the user module (`axle_codegen/src/bitcode_link.rs`, `link_bitcode_module` in `axle_codegen_kernel/src/link.rs`). Ledger: §15.2 (Reste) and §977 (with B-09). `.claude/docs/codegen/binary/codegen-units.md` documents the existing split.

### B-06 — `stdlib_handle_classes` content-addressed

- **Description.** `program.stdlib_handle_classes: HashSet<TypeId>` is mutated by `stdlib_class::register_class` at several sites. For incrementality, the set must be derivable by query from the definition of each stdlib class.
- **Proposed refactor.** Instead of a global set, expose a query `is_stdlib_handle_class(type_def_path) -> bool` memoised by the class signature (notably the presence of the field `handle: i64`). The global set is derived at assembly.
- **Scope.** `axle_hir/src/program/mod.rs`, `axle_sema/src/hir_builder/stdlib_class/`.
- **Complexity.** S.
- **Dependencies.** None.
- **State (2026-11-29): OPEN.** The set is still a `pub` field of `HirProgram` (`hir_program.rs`) and is still inserted from several places: `program/fact_doors.rs:64` (the door), `program/model/value_type.rs:496`, and the register path `hir_builder/function/mod.rs:446` (`register_class`). Ledger: §978 (with B-07 and B-12).

### B-07 — `AnalyzeOptions` reified as an input

- **Description.** Today `AnalyzeOptions` is passed by value to `analyze_with_opts`. For the query system, it must be an *input* of the `Db`, identified by a hash, in order to take part in the fingerprints.
- **Proposed refactor.** `AnalyzeOptions` implements `StableHash`. `Db::set_input::<AnalyzeOptionsQ>(opts)`. Any query that reads `opts` (the majority) records the dependency.
- **Scope.** `axle_sema/src/hir_builder/api.rs` (struct at line 49 and the builders).
- **Complexity.** S.
- **Dependencies.** None.
- **State (2026-11-29): OPEN.** `AnalyzeOptions` is a plain `Clone` struct (`api.rs:44-86`), no `StableHash` exists. Ledger: §978.

### B-08 — Shared and mutable `SourceMap`

- **Description.** `SourceMap::new()` is created and discarded at each call in `pipeline.rs`. For multi-file, it must persist.
- **Proposed refactor.** `Db` owns a shared `SourceMap`. `set_input::<SourceFileQ>(path, bytes)` records the `SourceId ↔ PathBuf` mapping once. The cached HIR spans refer to a stable `SourceId`.
- **Scope.** `axle_diagnostics/src/source.rs:85` (`SourceMap`: make it `Default` or operable through add/remove), `axle_cli/src/pipeline/`.
- **Complexity.** S.
- **Dependencies.** None.
- **State (2026-11-29): OPEN.** `SourceMap::new()` is still called per invocation: `axle_cli/src/pipeline/front.rs:195`, `:262`, `:283`, `:300`, `axle_cli/src/pipeline/workspace.rs:195` and `pipeline/mod.rs:401`. Ledger: §979 (with B-11).

### B-09 — `mcg.functions` keyed by symbol, not by index

- **Description.** Today `mcg.functions` is a `Vec` indexed by `FunctionId.0`. If `LlvmFnBitcodeQ(def_path)` is cached and assembled later, the indices must be reconstructed.
- **Proposed refactor.** Keep the internal `Vec` in `ProgramCodegen`, but add an index `HashMap<DefPath, FunctionValue>` maintained at assembly time. The codegen call sites look up by `DefPath` (via `IdResolver`), not by `FunctionId.0`.
- **Scope.** `axle_codegen/src/hir_codegen/ctx/program_codegen.rs` (the vector itself is the private field `functions` of `ModuleCg`, `hir_codegen/ctx/module_cg.rs`, typed `Vec<Function<'ctx>>`, and written only by `declare_function`).
- **Complexity.** M.
- **Dependencies.** B-01 (DefPath).
- **State (2026-11-29): OPEN.** Index-keyed and frozen after pass 2 (`module_cg.rs`). Ledger: §977 (with B-05).

### B-11 — Remove the global `OnceLock` of `stdlib_metadata()`

- **Description.** The `OnceLock<StdlibMetadata> CELL` in `pipeline/mod.rs:181-182` is a process-wide singleton. For the query system, `StdlibMetadata` must be an input of the `Db` (with its hash as the fingerprint), not a singleton.
- **Proposed refactor.** The `Db` owns the `StdlibMetadata` loaded from `STDLIB_METADATA` at start-up. No more `OnceLock`. This is compatible with the watch mode (reloaded only if the compiler binary changes, which never happens during a watch session).
- **Scope.** `axle_cli/src/pipeline/`.
- **Complexity.** S.
- **Dependencies.** None.
- **State (2026-11-29): OPEN.** The singleton is `static CELL: OnceLock<StdlibMetadata>` in `axle_cli/src/pipeline/mod.rs:181-182`. The blob is now the merge of `axle_stdlib::STDLIB_METADATA` and `axle_runtime::RUNTIME_METADATA` (`mod.rs:171-202`). Ledger: §979 (with B-08).

### B-12 — Stable fingerprint sources for AST/HIR

- **Description.** Stable hash of the AST/HIR structs without the Spans. See §3.5.
- **Proposed refactor.** Add a `StableHash` derive macro (a new crate `axle_stable_hash_macros`, or integrated into `axle_db`). Annotate the AST and HIR structs with `#[derive(StableHash)]` + `#[stable_hash(skip)]` on the Spans and NodeIds.
- **Scope.** Touches about 50 structs in `axle_ast/` and `axle_hir/`. Mechanical, but touches many files.
- **Complexity.** M (the cost is not the logic but the sweep).
- **Dependencies.** None.
- **State (2026-11-29): OPEN, not started.** No `StableHash` or `StableHasher` exists in `crates/`. A whole-program HIR hash already exists, used by pass observation (`axle_hir/src/program/fingerprint.rs`, `fingerprint_program` in `axle_sema/src/pass/watch.rs`); it is not a per-item derive. Ledger: §978.

### Blocker summary — ordering table

| Implementation step | PREREQUISITE blockers | Optional but desirable |
|---|---|---|
| 0 (axle_db scaffold) | — | B-12 (can be added in parallel while writing) |
| 1 (TokenizeQ + ParseModuleQ) | B-08 (SourceMap), B-11 (stdlib), B-12 | — |
| 2 (`HirItemQ` file-level) | B-07 (AnalyzeOptions) | B-02 (LowerCtx split, otherwise bypassable through a wrapper API) |
| 3 (function-level HIR) | B-01 (DefPath), B-02 (LowerCtx split), B-03 (function-local HirNodeId) | B-04 (StringId) |
| 4 (`LlvmFnBitcodeQ`) | B-01, B-05 (function-isolated emission), B-09 (mcg keyed by symbol) | B-04, B-06 |
| 5 (local analyses) | step 3 complete | — |
| 6 (global analyses / fixpoint) | step 5 complete | — |
| 7 (effective function-level codegen cache) | step 4 complete + bitcode link validated | — |
| 8 (disk cache) | — (the memory cache works without disk) | — |
| 9 (watch mode) | step 8 useful but not strictly required | — |
| 10 (LSP integration) | step 9 useless (the LSP does not need the CLI watch); steps 0-7 suffice | — |

---
## §5. Ordered implementation plan

> **State (checked 2026-11-29).** No step has started: `crates/0-base/axle_db` does not exist (step 0), and the blockers each step requires are open (§4). Paths that the smoke tests below name and that are absent from the tree: `tests/samples/compile_pass/numerics/mandelbrot.axle`, `crates/6-tools/axle_lsp/tests/incremental_responsiveness.rs`, `tests/incremental/`. The `notify` crate is not a workspace dependency.

Each step is a standalone deliverable — mergeable code, green tests, smoke test passing. **Before** each step, lift the PREREQUISITE blockers (see the table in §4).

Each step below specifies: **deliverable**, **bash smoke test**, **quantitative success criterion**.

### Step 0 — Scaffold `axle_db`

**Deliverable.**
- New crate `crates/0-base/axle_db/` (see the layout in §2.6).
- `trait Query`, `struct Db`, `struct Fingerprint(u128)`, `CompilerVersion`.
- `MemoryCache` (DashMap-based), no disk yet.
- `set_input::<I>(value)` + `query::<Q>(key)`.
- README explaining how to add a query (see §6.3).
- Internal smoke tests: `tests/trivial_query.rs`, `tests/dep_tracking.rs`, `tests/red_green.rs`, `tests/cycle_detection.rs`.

**Bash smoke test.**

```bash
cd crates/axle_db
cargo test --lib
cargo test --test trivial_query
cargo clippy -- -D warnings
```

**Success criterion.**
- Tests green.
- No possible panic in production code (`unwrap` / `expect` forbidden outside tests — CONV-021/022, guarded by the `axle_internal_lint` rules `no-unwrap` and `no-panic-family`).
- Crate compiles in under 5 s from cold.
- A trivial query of the type `square(x) -> x*x` is memoised correctly (checked in `trivial_query.rs`).
- A `cycle_detection.rs` returns `DbError::Cycle` without panicking.

### Step 1 — Query `parse_file` (file-level)

**Required blockers.** B-08, B-11, B-12 (parse only, so StableHash is enough on the tokens).

**Deliverable.**
- `axle_parser/src/queries.rs`: `TokenizeQ`, `ParseModuleQ`.
- `axle_cli/src/pipeline/`: new path `run_pipeline_via_db(db, source_id) -> Result<HirProgram, ()>` that calls `db.query::<ParseModuleQ>(src_id)` instead of manual tokenize+parse. For this step, **only the first two phases are switched into the Db**; sema and codegen are still called directly.
- Env var `AXLE_DB_DISABLED=1` bypasses the `Db` (passthrough mode).

**Bash smoke test.**

```bash
cd crates/6-tools/axle_cli
cargo test --test integration

# Idempotence: 2 successive builds must be byte-identical
cargo run -- build tests/samples/compile_pass/control_flow/try_catch_basic.axle -o /tmp/a.exe
cargo run -- build tests/samples/compile_pass/control_flow/try_catch_basic.axle -o /tmp/b.exe
cmp /tmp/a.exe /tmp/b.exe   # diff → fail

# Timing: the 2nd build via watch mode (coming at step 9) must be faster
# For step 1, measure the parse-only cost manually:
hyperfine --warmup 2 --runs 10 \
  'cargo run --release -- build tests/samples/compile_pass/numerics/mandelbrot.axle -o /tmp/m.exe'
```

**Success criterion.**
- All the existing tests pass (the workspace baseline must be measured again; no figure is kept here).
- `AXLE_DB_DISABLED=1` reproduces the current mode byte-for-byte.
- The parse cost does not regress (≥ 0 % change).

### Step 2 — Query `build_module_hir` (file-level)

**Required blockers.** B-07 (AnalyzeOptions input), B-08, B-11.

**Deliverable.**
- `axle_sema/src/queries/mod.rs`: `BuildModuleHirQ`, which does *all* the sema pipeline in a single query (no function-level decomposition yet).
- Output: `Result<HirProgram, Vec<SemanticError>>`.
- Fingerprint: hash of `ParseModuleQ.output` + `AnalyzeOptionsHash`.
- `axle_cli/src/pipeline/`: switch `run_analysis_pipeline` to `db.query::<BuildModuleHirQ>`.

**Smoke test.**

```bash
# First build (cold cache)
time cargo run --release -- build /tmp/big_test.axle -o /tmp/o1.exe

# Build again, no change (warm cache, expecting fast)
time cargo run --release -- build /tmp/big_test.axle -o /tmp/o2.exe

# Idempotence
cmp /tmp/o1.exe /tmp/o2.exe
```

**Success criterion.**
- No-op build (second invocation, source unchanged): sema + parse skipped through the cache → total time dominated by codegen + lld. **Expected: 30-40 % speedup** on a 1 kLOC file.
- All the existing tests green.
- Disk cache not involved yet (memory only).

### Step 3 — Cross-file ID refactor

**Required blockers.** B-01 (DefPath), B-02 (LowerCtx split), B-03 (function-local HirNodeId), B-04 (StringId).

**Deliverable.**
- `axle_hir/src/ids.rs`: `DefPath` newtype + `FunctionId`/`TypeId` documented as intra-session.
- `axle_sema/src/hir_builder/tables/mod.rs`: `IdTable` is built from a `WorkspaceDefMapQ` query rather than by an imperative walk.
- `LowerCtx` split into `ProgramCtx + FunctionCtx<'p>`.
- `HirNodeId` reset to 0 per function.
- All the maps `HirProgram::{may_throw, purity, …}` keep using `FunctionId` for internal ergonomics, but with a `def_path → FunctionId` *resolver* at assembly time.

**Smoke test.**

```bash
cargo test --workspace
tools/watchdogs/check_layers.sh
cargo clippy --workspace -- -D warnings
```

**Success criterion.**
- All the workspace tests and the cross-pass invariants (`crates/2-sema/axle_sema/tests/invariants.rs`) green.
- No observable change on the CLI side (single-file build identical).
- No performance regression above 5 %.

### Step 4 — Query `lower_function_to_hir` (function-level)

**Required blockers.** step 3.

**Deliverable.**
- `axle_sema/src/queries/hir.rs`: `HirItemQ(def_path)`.
- `axle_sema/src/queries/signatures.rs`: `FunctionSignatureQ(def_path)`, `TypeSignatureQ(def_path)`.
- `axle_sema/src/queries/decl_index.rs`: `ModuleDeclIndexQ`, `WorkspaceDefMapQ`.
- The `build_with_ctx` orchestration is decomposed: `BuildModuleHirQ` remains useful only as the final assembly query (it can be removed if one prefers to consume `FinalHirProgramQ`).

**Smoke test.**

```bash
# Critical test: fine invalidation
echo "// edit one fn" >> tests/samples/compile_pass/numerics/mandelbrot.axle
time cargo run --release -- build tests/samples/compile_pass/numerics/mandelbrot.axle -o /tmp/o.exe
# Re-run: must be ~30 % faster thanks to the function-level cache
time cargo run --release -- build tests/samples/compile_pass/numerics/mandelbrot.axle -o /tmp/o.exe
```

**Success criterion.**
- Edit of one function in ten → sema time reduced by ~80 %.
- Tests green.

### Step 5 — Function-local sema analysis queries

**Required blockers.** step 4.

**Deliverable.** One query per analysis:
- `AnalyzePurityQ`, `AnalyzeTerminationQ`, `AnalyzeTailCallQ`, `AnalyzeArenaUsageQ`, `AnalyzeLoopShapeQ`, `AnalyzeCtorInitQ`, `AnalyzeInlineDecisionQ`, `AnalyzeMainSignatureQ`, `AnalyzeParamAbiAttrsQ`.
- All memoised by `DefPath`.
- `TransformPreQ`, `TransformPostQ` (transform queries).
- 6 check queries (`CheckOwnershipQ`, `CheckFlowQ`, etc.).
- `FinalHirFunctionQ`, which aggregates.

**Smoke test.**

```bash
# Purely local body edit: only the edited fn must re-run sema
cargo run --release -- build foo.axle --timings -v
# observe in stderr:
# [axle] parse  : 0.5ms
# [axle] sema   : 1.2ms   (vs ~80ms in full)
```

**Success criterion.**
- 95 % of the analyses skip their compute on a local edit.

### Step 6 — Global analysis queries (fixpoint)

**Required blockers.** step 5.

**Deliverable.**
- `MayThrowSeedQ` (function-local).
- `CallGraphQ` (workspace level).
- `MayThrowSetQ` (memoised fixpoint, full recompute if the seeds OR the call graph change; see §3.4.2).

**Smoke test.**

```bash
# Edit that adds a `throw` in a fn called by 5 others
# → may_throw must propagate incrementally
```

**Success criterion.**
- `MayThrowSetQ` recomputes only if the seeds OR the call graph change.
- Tests green.

### Step 7 — Query `lower_function_to_llvm` (function-level)

**Required blockers.** step 6, B-05 (function-isolated emission), B-09 (mcg keyed by symbol).

**Deliverable.**
- `axle_codegen/src/queries/fns.rs`: `LlvmFnSignatureQ`, `LlvmFnBitcodeQ`.
- `axle_codegen/src/queries/types.rs`: `LlvmTypeLayoutQ`.
- `axle_codegen/src/queries/assemble.rs`: `ModuleAssemblyQ`, which `link_in_module`s the bitcodes.
- `axle_codegen/src/queries/link.rs`: `FinalBinaryQ`, which calls lld.

**Smoke test.**

```bash
# Local edit: LLVM must re-run only on the modified fn
time cargo run --release -- build big.axle -o /tmp/o.exe
echo "// trivial change" >> big.axle  # change body of one fn
time cargo run --release -- build big.axle -o /tmp/o.exe
# Expected: 2nd build dominated by lld, not by LLVM opt
```

**Success criterion.**
- Incremental build with 1 modified fn out of 100: total time ≤ 10 % of the full rebuild.
- The produced binary is byte-identical to a full rebuild (determinism).

### Step 8 — Disk cache persistence

**Required blockers.** Steps 1-7 providing all the serialisable outputs.

**Deliverable.**
- `axle_db/src/cache/disk.rs`: `DiskCache` sharded under `target/.axle-db/<query_name>/<key_hash_hex_prefix_2>/<key_hash_hex>.bin`.
- `Db::open(path)` loads the index.
- `Db::flush()` serialises the state (best effort, does not fail the build).
- File lock `.axle-db/.lock`.
- Eviction: no LRU in this first iteration (see §7.4); only a check of the **total size**; above `MAX_CACHE_SIZE_BYTES` (default 2 GB), the oldest files by `mtime` are deleted at start-up. Documented as to be iterated.

**Smoke test.**

```bash
# Cold build, kill, cold-restart
rm -rf target/.axle-db/
cargo run --release -- build big.axle -o /tmp/o.exe
# Disk cache written
ls target/.axle-db/
cargo run --release -- build big.axle -o /tmp/o.exe   # cross-process cache hit
```

**Success criterion.**
- Cross-process cache hit: a 2nd invocation on the same unchanged file must cost almost as little as a `cmp` (deserialise + assemble).
- `rm -rf target/.axle-db/` gives back a full cold build, byte-identical.

### Step 9 — CLI watch mode

**Required blockers.** step 8 (ideal but not strict).

**Deliverable.**
- `axle build --watch <path>`: starts the watcher through the `notify` crate.
- Rebuilds on event, 200 ms debounce.
- The `Db` stays in memory between rebuilds — no `Db::open` cost.

**New dependency.** Add `notify = "6"` to the workspace `Cargo.toml`.

**Smoke test.**

```bash
# Launch in background
cargo run --release -- build --watch foo.axle &
PID=$!

# Modify the source
echo "// touch" >> foo.axle
# Check that the rebuild triggered within 500 ms

kill $PID
```

**Success criterion.**
- Latency from edit to rebuilt binary < 500 ms for a 1 kLOC file after the first build.

### Step 10 — LSP integration

**Required blockers.** steps 0-7. Step 8 useful but not strict (the LSP does not need to persist between sessions).

**Deliverable.**
- `axle_lsp/src/analysis.rs`: replace `analyze_once` with a shared live `Db` that answers `did_change` via `set_input` + `query::<FinalHirProgramQ>`.
- The `last_good_analysis` fallback can be removed: the `Db` already caches the last green state.
- Reuses the **same `axle_db` crate** as the CLI: zero drift between LSP and compiler (major strategic gain).

**Smoke test.**

```bash
# Launch axle_lsp and send didChange in a loop; check that the latency
# of each response decreases after the first full analyze.
cargo test -p axle_lsp --test incremental_responsiveness
```

**Success criterion.**
- Response latency < 50 ms on a typical didChange (single-line edit) after warm-up.
- No more full `analyze_once` call on the hot path.

---
## §6. Invariants

### 6.1 Properties that the query system MUST preserve

> **State (checked 2026-11-29).** The invariants are the target of the query system; none is enforced by it yet, since it does not exist. Two of them already have a guard on the current pipeline: the byte-identical determinism of a split build (`crates/6-tools/axle_cli/tests/integration/codegen_unit_equivalence.rs`, `test_codegen_units_split_build_is_byte_identical_across_runs`) and the seed invariance of the IR (`hash_seed_invariance_ir.rs`). The no-`unwrap` rule of I-4 is held by the `axle_internal_lint` pass `no_unwrap.rs`.

#### I-1: Strict determinism

- `Q::compute(key, db)` is a pure function of the inputs (declared through dep tracking).
- **No I/O** in `compute` other than through the `Db` (which tracks it).
- **No RNG** without a seed declared as an input.
- **No `now()`** without a time declared as an input.
- **No non-deterministic `HashMap`** in the outputs: use `BTreeMap` for ordered observable outputs (or sort explicitly).

Consequence: `axle build` with `AXLE_DB_DISABLED=1` must produce **byte-for-byte** the same output as with the cache. CI test to add (see §6.4).

#### I-2: Idempotence

- `db.query::<Q>(k)` called twice in a row returns the same value.
- No hidden mutable state in the query (no `static mut`, no business `OnceLock` — except the input registry of the Db, and constants).

#### I-3: Soundness (incremental correctness)

**Definition.** An incremental build produces the same binary as a from-scratch full rebuild on the same sources.

Conditions:

a. Every piece of information read by a query must be declared as a dependency (through the runtime dep tracker).
b. No cross-query mutation: `Q::compute` does not mutate the outputs of other queries.
c. The `Fingerprint` of an output is complete: two semantically identical outputs produce the same hash, and two different outputs always produce a different one (with high probability — ahash128 collision ≈ 2⁻⁶⁴ per pair).

Verification: a CI test that compares full rebuild vs incremental over 100 random edit-rebuild scenarios.

#### I-4: No panic in production

Inherited from CONV-021/023. Every `compute` returns `Result<T, E>` or `Output` (where `Output` is either the expected value or a cached `Vec<Error>`). No `unwrap`/`expect` in `axle_db` nor in the queries (except in tests).

#### I-5: Backward compatibility

`axle build` without the `--watch` flag and without `AXLE_DB_DISABLED` must always work. The query system is an **implementation detail** in this invocation. If the disk cache is absent / corrupted / inaccessible → silent fallback to a cold rebuild.

`AXLE_DB_DISABLED=1` disables the cache completely. Preserved for deterministic CI reproducibility. (The variable does not exist in the tree yet.)

#### I-6: Mandatory version stamp

Every serialised cache contains the `CompilerVersion`. Mismatch at load → discard. **A minor compiler update invalidates the entire user cache**. This is conservative but sound.

### 6.2 Rules for adding a new pass

To be documented in `axle_db/README.md`. Skeleton:

```rust
// 1. Define the key and the output.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MyPassKey(pub DefPath);

#[derive(Clone, Serialize, Deserialize)]
pub struct MyPassOutput {
    pub something: Vec<u32>,
    // would derive StableHash if nested inside another cache
}

// 2. Define the query unit struct.
pub struct MyPassQ;

impl Query for MyPassQ {
    type Key = MyPassKey;
    type Output = MyPassOutput;
    const NAME: &'static str = "my_pass";

    fn fingerprint(key: &Self::Key, db: &Db) -> Fingerprint {
        // Hash of the structural inputs (queries called).
        // The runtime handles it through the DepEdges recorded at the previous
        // compute. We can often return Fingerprint::ZERO here, because the
        // red/green mechanism takes care of the rest (see §3.3).
        Fingerprint::ZERO
    }

    fn compute(key: Self::Key, db: &Db) -> Self::Output {
        // 1. Ask for all the deps via db.query::<…>.
        //    EACH call is tracked automatically.
        let hir = db.query::<HirItemQ>(HirItemKey(key.0.clone()));

        // 2. Compute the output.
        let something = compute_something(&hir);

        // 3. Return.
        MyPassOutput { something }
    }
}

// 3. Register in the query registry (in the lib.rs of the crate
//    containing the query, or in an init at Db start-up).
//    The exact mechanism depends on the final implementation of the Db; see the §8 annex.
```

**Hard rules.**

- No panic. If the query can fail (typing error, etc.), `Output` must be a `Result<…, Vec<Error>>`.
- No mutation: `compute` takes `db: &Db`, not `&mut Db`.
- No infinite loop: if a query can diverge (e.g. poor termination), wrap it in a `compute_with_timeout` with a hard budget.
- No pseudo-randomness without a declared seed.
- Every fingerprint must derive from queries registered as deps. A query that reads `std::env::var("FOO")` without declaring it as an input of the `Db` violates the invariant — **forbidden**.
- If the query has a non-trivial cost, add a benchmark in `axle_bench/`.

### 6.3 Documentation to produce

- `crates/0-base/axle_db/README.md` — guide for adding a query (see above).
- `.claude/docs/incremental/` (new) with sub-pages:
  - `overview.md` — overview.
  - `dep-graph.md` — schema + glossary.
  - `red-green.md` — invalidation algorithm.
  - `fingerprinting.md` — `StableHash` rules.
  - `troubleshooting.md` — "the incremental build gives a different result from the full rebuild, how to debug it" (`AXLE_DB_DISABLED=1` + diff).
- `crates/2-sema/axle_sema/queries/README.md` — list of the sema queries.
- `crates/3-codegen/axle_codegen/queries/README.md` — list of the codegen queries.

None of these pages exists today (checked 2026-11-29).

### 6.4 CI tests to add

- `tests/incremental/determinism.rs` — for each sample, compile with `AXLE_DB_DISABLED=1` then without, and `cmp` the binaries.
- `tests/incremental/soundness.rs` — over N random edits, the incremental binary matches the from-scratch binary.
- `tests/incremental/perf.rs` — perf guard: on a trivial edit of one fn in 100, the rebuild takes < 15 % of the full rebuild.

None of these tests exists today (`tests/incremental/` is absent).

---
## §7. Technical decisions to validate

> **State (checked 2026-11-29).** The decisions below are not yet taken in code. Dependencies checked in `Cargo.toml`: `dashmap = "6"` (line 139) is a workspace dependency; `bincode = { version = "2.0", features = ["serde"] }` (line 97) is one too; `parking_lot`, `postcard`, `ahash`, `notify` and `salsa` are not.

### 7.1 Salsa or in-house implementation

**Detailed comparison.**

| Criterion | salsa 0.x (mainstream) | salsa-2022 | In-house |
|---|---|---|---|
| Status | Maintenance | Not stable, never 1.0 | To write (~600 LoC estimated) |
| Macro complexity | `#[salsa::query_group]` imposes a trait, `#[salsa::tracked]` imposes a `'db` lifetime that propagates to all the outputs | Same, more invasive | No macro required — standard `Query` trait |
| `no panic` conformance (CONV-021/023) | Salsa calls `expect` internally on the storage. Cycle recovery via `cycle_fn`. Not drop-in compatible with our rule. | Same | Direct |
| Layering R-01…R-09 | An `axle_*` dependency → `salsa` must be added to the workspace. salsa pulls in tokio (no, in fact only `parking_lot` and `dashmap`, of which `dashmap` is already a workspace dependency). Acceptable. | Same | `dashmap` is already a workspace dependency (`Cargo.toml:139`); `parking_lot`, `postcard` and `ahash` would have to be added |
| Cross-process serialisation | No native support. Salsa stores in memory; one must write one's own serialiser on the outputs. | Same | Trivial via postcard on each `Output` (existing via `Serialize`) |
| Format-stable across versions | N/A: the library stores in memory | N/A | Guaranteed by the CompilerVersion stamp + postcard's stability |
| Dep tracking | Automatic via the `tracked` macro | Same | Automatic via a thread-local exec stack (similar mechanism) |
| Red/green marking | Yes, built in | Yes, built in | To implement (~150 LoC) |
| Cycle detection | Yes, with recovery functions | Same | To implement (~30 LoC, panic-free) |
| Parallelisation | Not by default (single-threaded snapshot); evolving | Aims for yes via "parallel salsa" | Easy: thread-local exec stack, `DashMap` cache |
| Debug tooling | `salsa::debug`, modest | Same | To add (introspection via `db.dump_deps`) |
| API surface to learn for the team | High (macros + jars + ingredients) | Higher | Low (trait + 2 methods) |
| Risk of upstream breakage | Moderate (mainstream on pause) | High (preview) | None |

**Verdict.** **In-house**, deliberately minimal scope. The complexity of the system lies largely in the *structuring of the business queries* (the ~20 queries to define), not in the runtime. Reimplementing the runtime costs us ~600 LoC; consuming salsa costs us an open-ended dependence on salsa's evolution + a polluting `'db` lifetime + possible adaptations for persistence.

The case in which one would **go back to salsa**: if the in-house runtime proved to stagnate on dep-tracking bugs, or if one wanted to scale toward complex pre-emptive parallelisation. For the current scope (Axle with ~50 kLoC of expected user source, parallelisation deferred), in-house is the right choice.

### 7.2 Disk cache serialisation format

**Choice: `postcard`.** Justification:

| Criterion | `bincode` 1.x | `bincode` 2.x | `postcard` | `rkyv` | `serde_cbor` |
|---|---|---|---|---|---|
| Compact | Yes | Yes | Yes (varints) | Very (zero-copy) | Medium |
| Stable format | Broken between 1 and 2 | To check | Stable, committed | Format-specific schema | Stable |
| `serde`-compatible | Yes | Yes | Yes | No (rkyv-specific derives) | Yes |
| no_std | Not really | To check | Yes | Yes | Limited |
| Zero-copy read | No | No | No | Yes (major gain on HirProgram) | No |
| Schema robustness | Weak — an added field breaks | Same | Weak — avoiding `#[serde(default)]` is not a lasting protection | Robust via schema | Robust (CBOR self-described) |
| Already in the workspace | Not any more (the workspace pins `bincode` 2.0) | Yes (`bincode = { version = "2.0", features = ["serde"] }`, `Cargo.toml:97`) | No — to add | No | No |

`bincode` 2.0 is **already** in the workspace, and is the serde adapter behind `stdlib_meta.bin` (`StdlibMetadata::encode`, `crates/0-base/axle_hir/src/stdlib_metadata/mod.rs:161`; the blob is positional, and its schema is versioned in `METADATA_VERSIONS.md`). **Initial temptation**: simply reuse it. **Why I reject it**: (1) the format of bincode is not guaranteed stable across versions. (2) The `CompilerVersion` stamp already protects us from breaking changes, so we can choose the best format on the other criteria.

`rkyv` would be tempting for zero-copy reads on `HirProgram`, but it introduces a cascade of specific derives that would pollute all the structs of `axle_hir`. Too invasive for an unproven gain in the first version. **To reconsider at step 8 or later** if profiling shows that deserialisation dominates.

`postcard`:
- Stable format, upstream commitment.
- Compact (varints on the indices, which is massive for our `Vec<HirNodeId>`).
- No new transitive dependency beyond `serde`.
- Compatible with no_std (useful if `axle_db` is packaged for constrained contexts in the future).

**Decision**: add `postcard = "1"` to the workspace, and retire `bincode` in the long term (step 1 still keeps bincode for `stdlib_meta.bin`; migration deferred).

### 7.3 Minimal granularity per layer

| Layer | Minimal granularity | Ideal granularity |
|---|---|---|
| Tokenize | file | file |
| Parse | file | file |
| HIR / sema lowering | file (step 2) | function-level (step 4) |
| Sema local analyses | function | function |
| Sema global analyses (may_throw) | workspace (fixpoint) | workspace incremental (step 6) |
| LLVM declare types | program | type-level (sufficient: very cheap) |
| LLVM declare functions | program | function-level (~ trivial) |
| LLVM emit body | **function-level** | function-level |
| LLVM opt pipeline | module-level | module-level (no incrementality here; absorb the cost in the relink) |
| Object emit | module-level | module-level |
| Link | binary-level | binary-level |

**Arbitration rule.** If fine granularity costs > 10× in complexity for < 5 % gain, take the coarser granularity (see the constraint of the ticket). Concrete consequence:

- LLVM opt is **not** made incremental pass by pass. It is too much instrumentation for a probable gain below 5 %. We absorb the cost.
- LLVM types are not made incremental aggressively — they are quick to declare.

### 7.4 Cache policy

**On disk:**
- **No LRU** in the first version. Simple eviction: if the sum of the sizes exceeds `MAX_CACHE_SIZE_BYTES` (default 2 GB), delete the oldest files (`mtime`) at start-up until under the threshold. Quick and acceptable for V1.
- **Time-based eviction**: not in V1. To consider for V2 (e.g. after 30 days without a touch).
- **Configurable via the env var `AXLE_DB_MAX_BYTES`**.

**In memory:**
- `DashMap` unbounded during the session.
- For a one-shot `axle build`, this has no effect (the process exits afterwards).
- For `axle build --watch` or the LSP: if memory use becomes an observed problem, add a cap (`MAX_MEM_ENTRIES` = 10 000 by default) with an intra-session LRU. Not a priority.

**Eviction by bump of `CompilerVersion`**: automatic at start-up, see §3.8.

### 7.5 Parallelisation strategy (preparation, not implementation)

The `Db` is `Send + Sync` (`DashMap` caches, thread-local exec stack). Pure queries can in theory run in parallel. **Parallelisation is not launched in this ticket**, but the ground is preserved:

- No `RefCell` in `axle_db`.
- All `Output`s are `Send + Sync` (`HirProgram`/`HirFunction` already are).
- Every per-fn `LowerCtx` (from B-02) is thread-isolated by construction.

A future parallelisation ticket could introduce a `Rayon` pool on the leaf queries (typically `LlvmFnBitcodeQ` over the ~100 functions of a program).

---
## §8. Annexes

> **State (checked 2026-11-29).** The code in §8.1 and §8.2 is pseudo-code for the target crate, not compiled code. The constants of §8.3 are not defined in `crates/0-base/axle_common/src/limits.rs` (which exists). The benchmark directory of §8.4 (`crates/6-tools/axle_bench/benches/incremental/`) does not exist. The "Before" column of §8.8 is checked against the tree: the names are current except where a path is given.

### 8.1 Examples of query signatures (Rust pseudo-code)

```rust
// crates/0-base/axle_db/src/query.rs

use std::hash::Hash;
use serde::{Serialize, de::DeserializeOwned};

/// Stable fingerprint of a value. 128-bit ahash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint(pub u128);

impl Fingerprint {
    pub const ZERO: Self = Fingerprint(0);
}

/// A memoisable query.
pub trait Query: 'static {
    type Key:    Hash + Eq + Clone + Serialize + DeserializeOwned + Send + Sync;
    type Output: Clone + Serialize + DeserializeOwned + Send + Sync;
    const NAME: &'static str;

    /// Computes the value. Calls to `db.query::<…>` record the dependencies;
    /// calls to `db.input::<…>` record the inputs.
    fn compute(key: Self::Key, db: &Db) -> Self::Output;

    /// Fingerprint of the output. Used by the dependants to decide
    /// whether their own cache stays valid. Default = hash of the serialised Output.
    fn output_fingerprint(out: &Self::Output) -> Fingerprint {
        let bytes = postcard::to_allocvec(out).unwrap_or_default();
        Fingerprint(ahash::RandomState::with_seeds(0, 0, 0, 0).hash_one(&bytes) as u128)
    }
}

/// A dependency recorded during a compute.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DepEdge {
    pub query_name: &'static str,
    pub key_hash:   u64,          // hash of Key
    pub fingerprint_at_call: Fingerprint, // what the dep returned
}

/// Entry stored in the cache.
#[derive(Clone, Serialize, Deserialize)]
pub struct CacheEntry<O> {
    pub output: O,
    pub fingerprint: Fingerprint,
    pub deps: Vec<DepEdge>,
    pub last_validated_gen: u64,
}
```

```rust
// Example: ParseModuleQ
use axle_ast::Program;
use axle_parser::ParseError;

#[derive(Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseModuleKey(pub SourceId);

pub struct ParseModuleQ;

impl Query for ParseModuleQ {
    type Key = ParseModuleKey;
    type Output = Result<Program, Vec<ParseError>>;
    const NAME: &'static str = "parse_module";

    fn compute(key: Self::Key, db: &Db) -> Self::Output {
        let tokens = db.query::<TokenizeQ>(TokenizeKey(key.0))?;
        // With `?`, the operator extracts the Vec<LexError>, and that is the output.
        axle_parser::parse(tokens)
    }
}
```

```rust
// Example: LlvmFnBitcodeQ
use axle_codegen::error::CodegenError;

#[derive(Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlvmFnBitcodeKey {
    pub def_path: DefPath,
    pub opt_level: OptLevel,
    pub target: TargetSpec,
}

pub struct LlvmFnBitcodeQ;

impl Query for LlvmFnBitcodeQ {
    type Key = LlvmFnBitcodeKey;
    type Output = Result<Vec<u8>, Vec<CodegenError>>;
    const NAME: &'static str = "llvm_fn_bitcode";

    fn compute(key: Self::Key, db: &Db) -> Self::Output {
        let final_hir = db.query::<FinalHirFunctionQ>(
            FinalHirFunctionKey(key.def_path.clone())
        )?;
        // Emits into an isolated LLVM mini-module.
        emit_function_to_isolated_bitcode(&final_hir, key.opt_level, &key.target)
    }
}
```

### 8.2 Data structures of the query system

```rust
// crates/0-base/axle_db/src/db.rs

use std::any::TypeId;
use dashmap::DashMap;
use parking_lot::RwLock;

pub struct Db {
    /// Inputs reified: sources, version stamp, analyze options.
    inputs: InputStore,

    /// Memory cache: TypeId(Q) -> { key_hash -> CacheEntry }.
    /// The `Box<dyn Any>` stores a typed `CacheEntry<Q::Output>`.
    memory_cache: DashMap<TypeId, DashMap<u64, Box<dyn AnyCacheEntry>>>,

    /// Disk cache (optional).
    disk_cache: Option<DiskCache>,

    /// Current generation: incremented at each set_input.
    current_generation: RwLock<u64>,

    /// Per-thread runtime: exec stack, dep collection.
    runtime: ThreadLocal<RefCell<QueryRuntime>>,

    /// Compiler version (stamp).
    compiler_version: Fingerprint,
}

/// Per-thread runtime state.
pub(crate) struct QueryRuntime {
    pub exec_stack: Vec<(TypeId, u64)>,   // cycle detection
    pub current_deps: Vec<Vec<DepEdge>>,  // dep being recorded
}
```

```rust
// crates/0-base/axle_db/src/inputs.rs

pub struct InputStore {
    sources: RwLock<HashMap<SourceId, (PathBuf, Vec<u8>, Fingerprint)>>,
    analyze_options: RwLock<(AnalyzeOptions<'static>, Fingerprint)>,
    stdlib_meta: RwLock<(Arc<StdlibMetadata>, Fingerprint)>,
}

impl InputStore {
    pub fn set_source(&self, sid: SourceId, path: PathBuf, bytes: Vec<u8>) {
        let fp = fingerprint_of_bytes(&bytes);
        let mut w = self.sources.write();
        w.insert(sid, (path, bytes, fp));
    }
    // ...
}
```

```rust
// crates/0-base/axle_db/src/cache/disk.rs

pub struct DiskCache {
    root: PathBuf,
    _lock: FileLock,
}

impl DiskCache {
    pub fn open(root: PathBuf) -> Result<Self, DbError> {
        std::fs::create_dir_all(&root).map_err(DbError::from)?;
        let lock = FileLock::try_acquire(&root.join(".lock"))?;
        Ok(Self { root, _lock: lock })
    }

    pub fn load_entry<Q: Query>(&self, key_hash: u64) -> Option<CacheEntry<Q::Output>> {
        let path = self.entry_path::<Q>(key_hash);
        let bytes = std::fs::read(&path).ok()?;
        postcard::from_bytes(&bytes).ok()
    }

    pub fn store_entry<Q: Query>(&self, key_hash: u64, entry: &CacheEntry<Q::Output>)
        -> Result<(), DbError>
    {
        let path = self.entry_path::<Q>(key_hash);
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
        let bytes = postcard::to_allocvec(entry)?;
        std::fs::write(&path, &bytes)?;
        Ok(())
    }

    fn entry_path<Q: Query>(&self, key_hash: u64) -> PathBuf {
        let hex = format!("{:016x}", key_hash);
        self.root
            .join(Q::NAME)
            .join(&hex[..2])
            .join(format!("{}.bin", hex))
    }
}
```

### 8.3 Centralised constants

To add to `axle_common/src/limits.rs` (or a new module `incremental.rs`). None of these constants exists in the tree today.

```rust
// crates/0-base/axle_common/src/limits/incremental.rs

/// Ceiling on the total size of the disk cache, in bytes. At start-up,
/// if the sum of the cache's files exceeds it, eviction by ascending mtime.
/// Configurable via the env var `AXLE_DB_MAX_BYTES`. Default 2 GB.
pub const MAX_CACHE_SIZE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Debounce of the watch mode between two successive fs events on the same path.
pub const WATCH_DEBOUNCE_MS: u64 = 200;

/// Ceiling on the number of memory entries per query. 0 = unlimited.
/// Only enabled in LSP / long-running watch mode.
pub const MAX_MEM_ENTRIES_PER_QUERY: usize = 10_000;

/// Magic number at the head of each cache entry. Bump if the structure
/// of `CacheEntry<O>` changes.
pub const CACHE_MAGIC: [u8; 4] = *b"AxDB";

/// Bump at each change of the shape of `AnalyzeOptions` or of the canonical
/// inputs. Part of the `CompilerVersion`.
pub const OPTIONS_SCHEMA_VERSION: u32 = 1;

/// Bump at each breaking change of the `CacheEntry<O>` schema or of the
/// encoding of the outputs. Part of the `CompilerVersion`.
pub const CACHE_FORMAT_VERSION: u32 = 1;
```

### 8.4 Proposed benchmarks

All in `crates/6-tools/axle_bench/benches/incremental/` (directory not yet created). Each bench measures **wallclock** over 10 runs (hyperfine-style), with a well-defined initial state.

| Bench | Scenario | Baseline | Target |
|---|---|---|---|
| `bench_cold_build` | First build, empty cache | full rebuild | ≈ same (overhead < 3 %) |
| `bench_noop_rebuild` | Rebuild without source change | full rebuild | < 5 % of the baseline |
| `bench_edit_one_body` | Rebuild after adding a `let x = 1;` in a fn (100-fn program) | full rebuild | < 15 % |
| `bench_edit_one_signature` | Rebuild after an arity change (50 affected call sites) | full rebuild | < 35 % |
| `bench_add_function` | Rebuild after adding an isolated fn | full rebuild | < 12 % |
| `bench_rename_local_var` | Cosmetic edit with no semantic effect | full rebuild | < 8 % |
| `bench_remove_function` | Rebuild after deleting an unreferenced fn | full rebuild | < 12 % |
| `bench_change_AnalyzeOptions` | Disable a transform through `TransformsToggle::try_disable` (the path that `axle_matrix` takes) | full rebuild | ≈ same (full invalidation OK) |
| `bench_lsp_didChange_latency` | LSP re-analysis after 1 keystroke | full `analyze_once` | < 50 ms / < 20 % of full |
| `bench_compiler_version_bump` | Simulate a compiler upgrade | full rebuild | ≈ same (cache purged) |

Numerical thresholds to validate after real measurements. The "< 15 % of full" target for `bench_edit_one_body` is ambitious but realistic if function-isolated codegen works well (the remaining cost = LLVM opt on the assembled module + lld).

### 8.5 Naming conventions

**Queries.** `<verb>_<noun>_at_<grain>` where:

| Verb | Meaning |
|---|---|
| `compute_` | returns a computed fact |
| `analyze_` | returns the result of an analysis (read-only on the input) |
| `lower_` | builds HIR from another |
| `emit_` | builds LLVM from HIR |
| `parse_`, `tokenize_` | front end |
| `check_` | returns `Vec<Error>` |
| `transform_` | returns a rewritten input |
| `link_`, `assemble_` | assembly steps |

Common suffixes: `_local`, `_at_workspace`, `_for_function`, `_for_type`.

Examples:
- `parse_module` (file-level)
- `lower_function_to_hir` (function-level)
- `analyze_function_purity` (function-local)
- `analyze_workspace_may_throw` (global fixpoint)
- `check_function_ownership`
- `emit_function_bitcode`
- `assemble_workspace_module`
- `link_workspace_binary`

**Key / Output structs.**

- `XxxKey` for the key: `ParseModuleKey`, `HirItemKey`.
- `XxxOutput` for complex outputs: `HirItemOutput`.
- `XxxQ` for the ZST query unit: `ParseModuleQ`.

**StableHash.**

- Every `pub struct`/`pub enum` traversed by a query has `#[derive(StableHash)]`.
- Every field of type `Span`, `SourceId`, `NodeId`, `HirNodeId` (pending B-03) receives `#[stable_hash(skip)]`.
- Documented in `.claude/docs/incremental/fingerprinting.md` (not yet written).

### 8.6 Summary map — what changes where

```
                        ┌───────────────────────────────────────────────┐
                        │           CURRENT CODE — IMPACT               │
                        └───────────────────────────────────────────────┘

Crate                  Files modified (est.)     New code        Notes
────────────────────── ───────────────────────  ─────────────── ───────────────────────
axle_db                — (new crate)             ~600 LoC         core query runtime
axle_common            +1 module (limits/inc.)   ~30 LoC          incremental constants
axle_diagnostics       +0 or +1 (SourceMap API)  ~20 LoC          add/remove source
axle_ast               ~30 files                 0 new LoC        StableHash derives only
axle_hir               ~25 files                 ~50 LoC          DefPath, StableHash derives, ids.rs
axle_parser            +1 module (queries.rs)    ~80 LoC          TokenizeQ + ParseModuleQ wrappers
axle_sema              +1 folder (queries/)      ~600 LoC         15+ queries, ctx refactor, IdTable
axle_codegen           +1 folder (queries/)      ~400 LoC         function-isolated emission +
                                                                  link_in_module assembly
axle_cli               pipeline.rs rewritten     ~150 LoC change  + watch mode (~100 LoC)
axle_lsp               analysis.rs simplified    ~50 LoC change   shared live Db

Total added          ~2 100 LoC                 of which ~50 % trivial queries (forwards)
```

### 8.7 Residual risks

| Risk | Probability | Impact | Mitigation |
|---|---|---|---|
| Subtle dep-tracking bug → incorrect but silent results | M | High | `tests/incremental/soundness.rs` random over N edits; `AXLE_DB_DISABLED=1` as oracle |
| Serialisation cost dominates on small queries | M | Low-Medium | Measure at step 8. If it is a problem, do not persist outputs below N bytes to disk |
| `inkwell::Module::link_in_module` (step 7) does not support some critical LLVM attributes | M | High | Test early — step 7 must have an end-to-end POC before continuing to steps 8+ |
| The function-isolated bitcode pattern invalidates some cross-function TBAA | L | Medium | Test with `--emit=llvm` on the vectorised samples; the sema↔codegen contract should not depend on that continuity |
| `notify` crate flaky on Windows (see SETUP-WINDOWS.md) | M | Low | Polling fallback of 1 s on Windows if `notify` fails |
| Lock contention: two simultaneous builds on the same project | Low | Low | Automatic passthrough mode with warning (see §3.7) |
| Cache reaches its maximum size → aggressive eviction breaking the hit rate | Low | Medium | Pluggable eviction policy at step 8 |
| Long LSP sessions → memory leaks in the Db | M | Medium | Enable `MAX_MEM_ENTRIES_PER_QUERY` in LSP mode. Test with a session stress run |

### 8.8 Before / after mapping

| Before (today) | After (query-based) |
|---|---|
| `axle_cli::pipeline` (`emit::compile_emit_with_opts` / `workspace::compile_workspace_emit`) | `db.query::<FinalBinaryQ>(target)`; sources injected via `db.set_input::<SourceFileQ>` |
| `tokenize_with_source(source, source_id)` | `db.query::<TokenizeQ>(TokenizeKey(src_id))` |
| `axle_parser::parse(tokens)` | `db.query::<ParseModuleQ>(ParseModuleKey(src_id))` |
| `axle_sema::analyze_with_opts(&program, opts)` | `db.set_input::<AnalyzeOptionsQ>(opts); db.query::<FinalHirProgramQ>(ws_id)` |
| `SemaPipeline::run_recovering` (`hir_builder/pipeline/orchestrate.rs`), the phase orchestrator | dep graph of the queries (the order is carried by the dependency chain) |
| `passes::preregister_ids` / `_signatures` / `lower_decls` (`hir_builder/passes/`) | `ModuleDeclIndexQ` + `WorkspaceDefMapQ` + `FunctionSignatureQ` + `HirItemQ` |
| `hir_passes::transforms_schedule::run_pre_check` | `TransformPreQ` memoised per fn |
| `hir_checks::ownership` (etc.) | `CheckOwnershipQ` memoised per fn |
| `hir_passes::transforms_schedule::run_post_check` | `TransformPostQ` memoised per fn |
| `hir_analyses::effects::may_throw::compute(&mut program)` | `MayThrowSetQ(ws_id)` |
| `hir_analyses::effects::purity::run` (etc.) | `AnalyzePurityQ(def_path)` |
| `axle_codegen::Compiler::compile_hir_to_binary(&hir, &out)` | `db.query::<FinalBinaryQ>(key)` |
| `ProgramCodegen::compile` 3-pass | `LlvmTypeLayoutQ` + `LlvmFnSignatureQ` + `LlvmFnBitcodeQ` + `ModuleAssemblyQ` |
| `LSP::analyze_once(source, path)` | `db.set_input::<SourceFileQ>(src_id, bytes); db.query::<FinalHirProgramQ>` |
| `LSP::last_good_analysis` fallback | removed (the Db cache holds the last green state) |
| `OnceLock CELL` for stdlib_metadata | `db.input::<StdlibMetadataQ>()` |
| `SourceMap::new()` created/discarded at each call | `db.source_map` shared |

### 8.9 Glossary

| Term | Definition |
|---|---|
| **Query** | Pure memoised function `Q::compute(Key, &Db) -> Output`. |
| **Db** | Container holding the cache, the inputs, the per-thread runtime. |
| **Input** | Canonical datum posed from outside (source bytes, options) via `db.set_input`. Not computed. |
| **DepEdge** | An edge `(query, key, fingerprint_at_call)` recorded during a compute. |
| **Fingerprint** | 128-bit ahash of an output or an input. |
| **Generation** | Monotonic counter bumped at each `set_input`. Serves as a quick check "already revalidated this tick?". |
| **Red/Green** | rustc algorithm: an entry is green if its deps have not changed in value (same output_fingerprint), red otherwise. Precision: a recompute with identical output → entry green without propagation. |
| **DefPath** | Stable cross-edit identifier of a HIR item (`"module::name"`). |
| **StableHash** | Derived trait that explicitly ignores Span and NodeId to produce a cross-build invariant hash. |
| **CompilerVersion** | Global fingerprint = `version + git_sha + stdlib_blob_hash + runtime_blob_hash + schema_versions`. Stamp of every disk cache. |
| **Workspace** | Set of modules compiled together. A single-file build is a workspace of one module. |

---
## Conclusion

> **State (checked 2026-11-29).** The blockers are still open (see "Limits / Uncabled"); the one partial result is B-05 at the codegen-unit level. The statements below describe the design as of 18 May 2026.

The Axle compiler is, **by luck**, structurally already very close to a query-friendly design:

- The analyses are already factored into named passes **ordered by a table** (`hir_analyses/schedule.rs`, executed by `axle_sema_kernel::pass::Pipeline`).
- The sema↔codegen contract is strict ("sema decides, codegen transcribes"), so caching enriched HIR yields deterministic LLVM IR.
- HIR dispatch is exhaustive: a change of variant breaks compilation, avoiding silent drift between the sema cache and codegen.
- Errors already come out deterministically.

The blockers are **B-01 to B-09, B-11 and B-12** (the numbering skips B-10: the multi-crate workspace exists, so the module and the crate are already possible cache units, see §0.4); B-12 is a comfort item, B-11 is trivial. The most invasive are B-02 (LowerCtx split) and B-05 (function-isolated codegen emission). The rest is mechanical.

The **ordered strategy** proposes 10 steps, each **mergeable and independently testable**, which decouple the delivered value (already a 30-40 % speedup at step 2 at file level) from the risk (the large codegen reshuffle is at step 7).

**Final recommendation**: start with B-01 + B-12 + B-08 in parallel (three short mechanical changes), then chain step 0 → 1 → 2 to deliver a first user-visible gain within two to three weeks of focused work. Steps 3-7 then multiply the size of the gain. Step 10 (LSP) strategically consolidates the sharing of the runtime between the CLI and the LSP — it is *the* long-term architectural gain (zero drift between LSP and compiler; the LSP becomes a caller of the same `Db` as the CLI).

---
