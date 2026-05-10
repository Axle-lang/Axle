# 04 — Semantic analysis (`axle_sema`)

> **Scope**: AST → HIR lowering, name resolution, type checks,
> ownership / exception / flow walkers, and the structural
> transform pipeline that hands codegen a final HIR.
>
> **Layer**: L2. Pure. No I/O, no globals, no `process::exit`.
>
> **Inputs / outputs**:
>
> ```text
> &ast::Program  →  Result<HirProgram, Vec<SemanticError>>
> ```
>
> Sister docs: `02-AST.md`, `03-PARSER.md` (input shape),
> `06-CODEGEN.md` (consumer of the resulting HIR), `09-MEMORY.md`
> (ownership keywords, escape rules, slot classes that this phase
> stamps), `specs/13-ERROR-MESSAGES.md` (E-code catalogue).

---

## 1. Public surface

`axle_sema/src/lib.rs` re-exports a single entry point and an
options builder:

```rust
pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts:    AnalyzeOptions<'_>,
) -> SemanticResult<axle_hir::HirProgram>;

pub struct AnalyzeOptions<'a> {
    pub stdlib_meta:       Option<&'a StdlibMetadata>,
    pub is_stdlib_module:  bool,
    pub inline_trivial:    bool,
    pub simd_capabilities: Option<SimdCapabilities>,
}
// constructors: for_user, for_stdlib, with_stdlib(meta),
//               with_inline_trivial(bool)
```

Callers never reach into `hir_builder`; everything goes through
`analyze_with_opts`. The CLI uses `for_user` / `with_stdlib`; the
LSP uses `for_user().with_inline_trivial(false)` so user `Call`
shapes survive into the analysis result for hover / signature-help.

---

## 2. Pipeline overview

`build_with_ctx` (in `hir_builder/mod.rs`) is the orchestrator.
The order below is not negotiable — see comments at each step in
the source for rationale.

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis                                        │
│    synthesize_prelude / synthesize_imports                 │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (passes/)                                    │
│    preregister_ids        — reserve TypeId/FunctionId      │
│    preregister_signatures — fn signatures, no bodies       │
│    lower_declarations     — bodies → HIR                   │
│    ctx.naming.ids.freeze()                                 │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms (transforms::pipeline::run_pre…)   │
│    const_fold → peephole+abs_idiom+array_idioms            │
│    → escape::promote_stack_allocations                     │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks (checks/)                               │
│    ownership · exception · flow · return_type              │
│    range_check · double_await · unsupported_features       │
├────────────────────────────────────────────────────────────┤
│ 4. Post-check transforms (run_post_check)                  │
│    inline_trivial → strength_reduce → dce                  │
│    → uninit_alloc → monotonic_break → slot_class           │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (analysis/)                                    │
│    may_throw · tail_call · purity · termination            │
│    arena_usage · ctor_init · loop_shape · main_signature   │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants                                        │
│    program.assert_well_formed / validate_references        │
└────────────────────────────────────────────────────────────┘
```

The pre-/post-check split exists because the trivial inliner can
substitute a body that surfaces consume / borrow patterns the
original `Call` shape never exposed. Inlining therefore *follows*
the safety walkers; folding and escape promotion *precede* them
because they only narrow value shapes the walkers analyse against.

---

## 3. Crate layout

```
crates/axle_sema/src/
├── lib.rs              — analyze_with_opts re-export
├── assignability.rs    — assignment / coercion type rules
├── error/              — SemanticError + named factories (E-codes)
├── pretty.rs           — debug pretty-printer for HIR
├── span_index.rs       — node-id → span lookup (LSP support)
└── hir_builder/
    ├── mod.rs          — build_with_ctx orchestrator
    ├── ctx.rs          — LowerCtx (program + naming + scopes + errors)
    ├── tables.rs       — IdTable: name → TypeId / FunctionId
    ├── scope.rs        — ScopeEnv, Symbol, SymbolKind
    ├── types/          — type expression resolution + caching
    ├── type_def.rs     — struct/class/interface/enum lowering
    ├── declaration_visitor.rs — top-level decl walker
    ├── function.rs     — function body lowering driver
    ├── stdlib_class.rs — builtin String / List / … class shapes
    ├── int_eval.rs     — compile-time integer evaluator (consts, arrays)
    ├── null_propagate.rs / null_scope.rs — nullable-flow tracking
    ├── bounds/         — array index range inference (infer + propagate)
    ├── util/           — shared helpers
    ├── expr/           — expression lowering (one file per family)
    │   ├── leaves/         literals, idents
    │   ├── binary/         arithmetic, comparison, logical
    │   ├── access_grp/     `.field`, `[]`, `?.`
    │   ├── coerce/         implicit + explicit conversions
    │   ├── ctrl/           ternary, `??`, match-as-expr
    │   ├── mem/            `new`, `malloc`, `free`
    │   ├── dispatch/       call resolution + method dispatch
    │   └── assignment.rs   `=` / `+=` / …
    ├── stmt/           — statement lowering
    │   ├── block.rs / if_stmt.rs / loops.rs / switch.rs
    │   ├── var_decl.rs / return_stmt.rs / exceptions.rs / misc.rs
    ├── passes/         — three pre-passes (see §4)
    ├── checks/         — blocking diagnostics (see §6)
    ├── transforms/     — structural rewrites (see §5)
    └── analysis/       — read-only fact-gathering (see §7)
```

---

## 4. Pre-passes (`hir_builder/passes/`)

Three sequential walkers, all over the AST, before any body is
fully lowered. This avoids declaration-order constraints — a
function may call another defined below it; an interface impl may
precede the interface.

| Pass | Role |
|------|------|
| `preregister_ids`        | Allocate `TypeId` for every struct/class/interface/enum/alias and `FunctionId` for every fn (incl. mangled class methods). Bodies untouched. |
| `preregister_signatures` | Resolve parameter / return types so call-site type checking has signatures available before bodies are walked. |
| `lower_declarations`     | Walk bodies. Builds `HirFunction` / `HirType` payloads in the slots reserved above. |

After `lower_declarations`, `ctx.naming.ids.freeze()` locks the
name → id tables. Every typed setter on `IdTable` asserts
`assert_unfrozen` so transforms can't accidentally mint a new id
that codegen wouldn't recognise.

---

## 5. Transform pipeline (`hir_builder/transforms/`)

Driver: `transforms::pipeline::run` (= `run_pre_check` +
`run_post_check`). Toggle table: `TransformsToggle`. Preset:
`PipelineConfig::for_opt_level(0)` enables every transform whose
module exists today; `PipelineConfig::for_lsp()` disables
`inline_trivial`, `dce`, `peephole`, `strength_reduce` so the LSP
span index sees the user's original expressions.

### Pre-check (before safety walkers)

| Order | Pass | Module | Role (one line) |
|-------|------|--------|-----------------|
| 1 | `const_fold`     | `const_fold.rs`     | Fold pure literal arithmetic (`2 + 3` → `5`, `!true` → `false`). |
| 2 | `peephole`       | `peephole.rs`       | Expression-level rewrites — `x + 0`, `x * 1`, `x == x`, etc. |
| 3 | `abs_idiom`      | `abs_idiom.rs`      | Statement-pair sibling of peephole — recognise `if x<0 { x = -x }` as `abs(x)`. |
| 4 | `array_idioms`   | `array_idioms.rs`   | Recognise `for i { a[i] = c }` / `for i { dst[i] = src[i] }` and rewrite to `HirStmtKind::ArrayFill` / `ArrayCopy` (codegen lowers to memset / memcpy). |
| 5 | `escape::promote_stack_allocations` | `escape/` | Mark allocations whose values never outlive the frame as stack rather than arena/heap. Sub-modules `collector` (gather edges) + `promoter` (apply). |

### Post-check (after safety walkers)

| Order | Pass | Module | Role |
|-------|------|--------|------|
| 6 | `inline_trivial`  | `inline_trivial.rs`  | Substitute small pure callees inline. Skipped by LSP. Runs after walkers because inlined bodies could expose new consume / borrow patterns. |
| 7 | `strength_reduce` | `strength_reduce.rs` | `x * 2^k` → `x << k`, `x % 2^k` → `x & (2^k-1)`, etc. |
| 8 | `dce`             | `dce.rs`             | Drop unused `let` bindings + unreachable statements left behind by earlier passes. |
| 9 | `uninit_alloc`    | `uninit_alloc.rs`    | When `let arr = T[N]` is fully overwritten by an immediately-following loop, drop the calloc zero-fill (codegen swaps `calloc` for `malloc`). |
| 10 | `monotonic_break`| `monotonic_break.rs` | Rewrite `for { if !flag { … flag = true on cond … } }` into `for { if flag break; … }` so LLVM sees the early-exit edge. |
| 11 | `slot_class`     | `slot_class.rs`      | Final storage-class annotation per local (stack / arena / shared / heap). Runs LAST so it sees the post-inline shape. |

Exact ordering and the rationale for the pre/post split are
locked in `transforms/pipeline.rs` doc comments.

---

## 6. Blocking checks (`hir_builder/checks/`)

Run between pre- and post-check transforms. Each appends to the
shared `Vec<SemanticError>`; none short-circuits the others —
users see the full diagnostic set in one shot.

| Check | E-codes | Role |
|-------|---------|------|
| `ownership/`         | E0281, E0501-E0508 | mut-never-mutated + flow-sensitive use-after-move tracker. |
| `exception_check`    | E0005 | Checked-exception propagation: every `throws T` reachable. |
| `flow/`              | E0001, E0008, E0009, E0013 | Reachability, missing return, break/continue outside loop, non-bool condition. |
| `return_type`        | E0001 | Return-expression compatibility with declared return type. |
| `range_check`        | no dedicated code, surfaces as E0001 with bounds-specific message | Reject standalone `a..b` outside `for` iterables. |
| `double_await`       | E0510 | Linear-use analysis on `Future<T>` handles. |
| `unsupported_features` | E0700-E0705 (E0702 reserved, gap) | Reject HIR shapes codegen does not yet lower (lambdas, async blocks, try-with-resources, unset, nested type decls, top-level globals, unresolved imports), with a span. Without this, codegen would surface a spanless `Unsupported`. |

Bounds analysis runs out of `bounds/` (`infer` + `propagate`) and
feeds the future bounds-check elimination transform; today its
output is consumed by codegen for safer index lowering.

### 6.1 Why no separate `axle_safety` crate

The pre-HIR design called for a dedicated `axle_safety` crate
sitting between sema and codegen with seven analyses
(use-after-free, double-free, null deref, bounds, data race,
auto-defer, escape). The crate was **retired**: five of the seven
were `Vec::new()` stubs, and the two real walkers were AST-based,
which became doubly obsolete when sema flipped to HIR-first. The
surviving checks were rewritten as `HirVisit` walkers under the
`checks/` table above. Future safety analyses slot into the same
channel — adding a new `HirExprKind` / `HirStmtKind` variant
breaks every `HirVisit` impl until it's handled, replacing the
retired crate's nominal coverage with real exhaustiveness.

### 6.2 What the language prevents by construction

Most of what the original safety spec listed never needs a walker:

- **Use-after-free across function calls** — `own<T>` consumed
  twice surfaces as E0280.
- **Double-free** — unreachable. At most one `axle_shared_free` is
  emitted per `shared<T>` path; arenas don't free individually;
  `free(ptr)` on a borrowed pointer is a type error.
- **Null dereference** — primitive types are non-nullable;
  `Nullable<T>` is opt-in (see `null_propagate.rs` for narrowing).
- **Data race on `shared<T>`** — refcount ops are atomic;
  `synchronized` plus the parameter-keyword rules prevent sending
  a `mut<T>` across `spawn`.

Genuinely *dynamic* gaps (bounds checks on non-constant indices,
fine-grained data race patterns on aliased non-shared data,
pointer arithmetic outside an array) are intentionally out of
scope today and tracked in `.claude/roadmap/remaining.md`. They
will land as additional `HirVisit` walkers in `checks/`, emitting
`SemanticError` through the same channel as the existing checks.
See [`09-MEMORY.md`](09-MEMORY.md) for the memory model itself.

---

## 7. Read-only analyses (`hir_builder/analysis/`)

Run after every structural transform so the bodies they classify
are final. They populate fields on `HirFunction` / `HirProgram`
that codegen consults directly.

| Analysis | Output / role |
|----------|---------------|
| `may_throw`      | Fixpoint: which user functions can propagate an exception. Drives codegen's polling-skip on calls to non-throwing callees. |
| `tail_call`      | Mark tail-position calls so codegen can attach `tail`. |
| `purity`         | Per-fn purity → codegen stamps `memory(none)`. Conservative: only pure-arith bodies light up. |
| `termination`    | Per-fn termination → codegen stamps `willreturn` / `mustprogress`. Bodies with loops or self-recursion stay `Unknown`. |
| `arena_usage`    | Per-fn arena flag — codegen's exit paths short-circuit on a single field read instead of re-walking the body. |
| `ctor_init`      | Per-ctor "all fields initialised" — lets codegen skip the pre-ctor `memset(self, 0)` at every `new T(args)` site. |
| `loop_shape`     | Per-loop "body has outer-continue" classification — picks increment-folded vs dedicated `update_bb` shape. |
| `main_signature` | Effective return type for `main` (with `void → i32` promotion) so codegen reads one field instead of re-deriving. |

---

## 8. Type checking & nullability

- `types/` resolves AST type expressions to `AxleType` against
  the `IdTable`. Resolution is cached per AST node.
- `assignability.rs` is the single arbiter for "can `T` flow into
  `U`?" — covers numeric widening, reference / nullable rules,
  generic instantiation, interface satisfaction.
- `null_propagate.rs` + `null_scope.rs` track which references
  are guaranteed non-null after a `if x != null { … }` branch,
  feeding back into expression lowering so a reborrow inside the
  guarded scope can drop the null check.
- `int_eval.rs` evaluates const-context integer expressions
  (array sizes, enum discriminants, `const N: i32 = …`).

---

## 9. Errors

- `SemanticError` lives in `error/`. Every variant has a named
  factory function; *no* multi-line inline `format!(` at the
  diagnostic site. (Project rule, see `core.md` §11.)
- All errors carry a `Span` and an `ErrorCode` (`E0xxx`). The
  catalogue + UX rules are in `specs/13-ERROR-MESSAGES.md`.
- `analyze_with_opts` returns `Err(Vec<SemanticError>)` sorted by
  span; partial HIR is not exposed to callers when errors exist.

---

## 10. L1 / L2 layering rules

`axle_sema` is a strict L2 crate. The 8 architectural rules
(`00-SETUP.md` §6) translate here as:

- May depend on `axle_common`, `axle_diagnostics`, `axle_ast`,
  `axle_hir`. Nothing else.
- May not depend on `axle_codegen`, `axle_runtime`, `axle_stdlib`,
  `axle_cli`, `axle_lsp`.
- Stdlib metadata flows in via `&StdlibMetadata` (a pure data
  structure from `axle_hir::stdlib_metadata`); sema never reads
  the filesystem.
- No globals, no `process::exit`, no logging side-effects.
- Errors are returned as `Vec<SemanticError>`; never panicked.

---

## 11. Tests

- Unit tests live next to each module (`expr/tests.rs`,
  `types/tests.rs`, `transforms/escape/tests.rs`, …).
- Integration tests in `crates/axle_sema/src/tests/` exercise
  full programs end-to-end against snapshots.
- The transform pipeline has its own toggle / preset tests in
  `transforms/pipeline.rs`.

Run: `cargo test -p axle_sema`.

---

## 12. Validation criteria

Sema is healthy when:

- `analyze_with_opts(prog, AnalyzeOptions::for_user())` produces
  a `HirProgram` for every conformant Axle source.
- `Err` paths surface a `Vec<SemanticError>` where every error
  has a non-empty `Span` and an `ErrorCode`.
- All transforms in §5 are reachable through
  `PipelineConfig::for_opt_level(0)`.
- All checks in §6 fire on their negative tests.
- `cargo clippy -p axle_sema -- -D warnings` is clean.
- `program.assert_well_formed()` + `validate_references()` pass
  in debug builds at the end of every analysis.
- No `panic!` / `unwrap` / `expect` outside tests.

Open work (BUG-SEMA-*, BUG-HIR-*) is tracked in
`.claude/roadmap/remaining.md`; multi-phase audit ledgers live in
`.claude/audit/`.
