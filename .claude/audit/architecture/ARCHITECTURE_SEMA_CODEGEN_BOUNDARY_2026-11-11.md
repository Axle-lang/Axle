# Sema ↔ codegen boundary: what `hir_codegen` still decides

> Snapshot of 11 November 2026. Scope: `axle_sema/src/hir_builder` and `axle_codegen/src/hir_codegen`,
> read against `.claude/docs/`. No change of behaviour is proposed here; the work to take is in the
> ledger (`§623`, `§552` to `§553`, `§559`, `§621`).

> Last review: 2026-11-29

## What holds

The boundary is broadly respected, and it must be said before the list of gaps:

| Checked | Finding |
|---|---|
| Read surface `hir_codegen/read/` | 2 903 lines in 18 files; each gate reads a field or a table that was stamped. The defaults are named with the direction of the error (`keeps_rtti_header`, `needs_zero_init`). |
| Conversions | `HirCastExpr` carries a stamped `CastKind`; the lowerer does not reclassify it. |
| Loop idioms | `loops/idiom.rs` emits only the `ArrayFill` / `ArrayCopy` / `ArrayMove` already stamped. |
| Diagnostics | Zero inline `internal_err("…")` or `unsupported(format!(…))` in `hir_codegen`: everything goes through `error::msg`. |
| Environment variables | No read in the two regions. |
| `unsafe { … }` | Disappears at lowering; only sema takes it into account. |

## The five gaps

### 1. The constructor of a class that declares none (`§623`)

`HirAllocation::ctor_fid` is an `Option`. The heap and the spawn lowerers now read the constructor
through one door, `read::class::site_constructor`: the stamped one when present, else the nearest
ancestor's. The ancestor walk therefore still lives in codegen, but it runs only for an unstamped site
(a hand-built fixture). A program analysed by sema stamps the inherited constructor on every site.

```
alloc/heap.rs        resolve_ctor → read::class::site_constructor(site.ty, site.ctor_fid)
concurrency/spawn.rs            → read::class::site_constructor(alloc.ty, alloc.ctor_fid)
```

The rule "which constructor initialises a subclass that has none" is a rule of the language: it belongs
to sema, whose `ctor_check` already resolves the constructors for its own refusals.

Target: `ctor_fid` always filled in by sema when a constructor must run, an explicit variant when none
runs (`CtorToRun::{Declared(fid), Inherited(fid), None}`), and the ancestor walk removed from
`read::class::site_constructor`.

### 2. The generic builtins dispatch on the type inside codegen (`§552`)

`builtins/hash.rs`, `builtins/cmp3.rs`, `builtins/sortkey.rs` and `builtins/print/coerce.rs` choose their emission by inspecting
`args[0].ty`: 133 shape tests on `HirType` among the four, 223 in all of `builtins/`. The module headers
own it: the choice is made there so that monomorphisation has nothing to rewrite.

The argument is real (a cloned body changes type without changing node) but it confuses two things:
*when* the decision is taken and *who* takes it. A sema pass that runs after monomorphisation can stamp
the strategy on the node (`HashStrategy::{Integer, Float, String, Fields(..)}`, `OrderStrategy`,
`PrintCoercion`), and codegen transcribes. Expected benefits:

- the types without a strategy become a sema diagnostic with a `Span`, instead of an internal codegen error;
- an HIR pass can specialise or fold `hash_key` / `cmp3` before LLVM;
- the table "which type hashes how" exists once (today it is spread over three files that must stay in agreement).

### 3. `signature_return_type`: a production fallback for test fixtures (`§553`)

`functions/return_policy.rs` recomputes the promoted return type when `effective_return_type` is `Unit`
and the declared type is not, or when the function is the program entry. The case exists only for a `HirFunction` built by hand by a test. The
fallback calls the canonical promoter, so it does not diverge; but it is production code whose only caller
is the harness, and it hides a forgotten stamp instead of reporting it. Target: the fixtures go through a
test constructor that calls `main_signature`, and the reader becomes a bare read.

### 4. Refcount atomicity without a node (`§621`)

Three emissions have no `RefcountInc` / `RefcountDec` node where `atomicity` could be read: the capture of
a closure, the release of its environment, `unshare`. They go through `ProgramCodegen::refcount_atomicity(class_id)`,
which replays the rule "shared between threads or not" from a program table. The table is stamped, so the
decision stays with sema; what is missing is the carrier. The fact lives in two places (the node, the table),
and a site without a node cannot receive a finer answer than its class.

Target: `ClosureEnvLayout` carries the atomicity of each capture, the `unshare` node carries its own, and
`refcount_atomicity` disappears.

### 5. The `T | null` wrap chosen by codegen at five boundaries (`§559`)

Sema stamps `CastKind::NullableWrap`, and `expr/casts.rs` transcribes it. Five other typed boundaries do not
read that stamp. Each calls `nullable::lift_into_slot`, or `expect_slot_shape` at `return`, which decides the
wrap from the HIR type of the source, not from the LLVM shape of the value:

```
exit/clean.rs            return            expect_slot_shape(ret_ty, v)
expr/control.rs          if-expression     lift_into_slot(result_ty, expr.ty, v)
mem/field.rs             field read        lift_into_slot(result_ty, inner_hir, loaded)
stmt/var_decl.rs         let               lift_into_slot(ty, init_expr.ty, v)
assignment/assign.rs     store             reconcile_store_shape(addr, v)
```

The earlier criterion, the LLVM type of the value, is gone, and with it the struct-payload ambiguity it
carried. The remaining gap: codegen still builds the wrap at these five boundaries from a type it reads
off the HIR rather than from a stamp. `reconcile_store_shape` (`assignment/store_shape.rs`) makes the same
move for an address stored in an integer field of an async frame.

Target: `lower_into_slot` (sema, `hir_builder/expr/coerce/into_slot.rs`) is the only door of every typed
boundary, and it sets the `NullableWrap`; the five calls become an assertion.

The site `stmt/drop_enum.rs` (`emit_shared_dec`) belongs to gap 4: it reads the class from the field type
because no node carries it.

### Already in the ledger, to be read with this record

- `refactor.md` 15.8: the refcount skip on a `Borrows` parameter, decided by an `if let HirExprKind::Param`
  that the lint does not see; a residual `TypeParam` emitted as a silent `i8`.
- `§288`: the `return` and `lower_into_slot` (overlaps gap 5).

## What the HIR does not carry

| Gap | Consequence | Status |
|---|---|---|
| `HirStmt` has no identity (`span`, `kind`) whereas `HirExpr` has a `HirNodeId` | a fact on an `if` is keyed by the id of its **condition** (`cold_if_arms`, `unpredictable_branches`); a rewrite of the condition loses the fact silently | id-keyed tables already listed in the ledger (`reference.md`); the statement identity is the cause (`§882`) |
| No origin mark on a desugared node (`for-of`, destructuring, interpolation, `?.`, `try`-with-resources) | a pass cannot tell what the user wrote from what lowering made; the LSP and the diagnostics fall back on the `Span` | record only — to open when a consumer needs it (`§882`) |
| Ten `bool` flags on the payloads (`nonnull`, `branchless`, `inclusive`, `value_owned`, `binding_owned`, `arena_per_iteration`, `arena_finalizers_per_iteration`, `has_outer_continue`, `refcount_on_capture`, `preserves_caller_locals`), 23 on `HirFunction` / `HirLocal` / `HirParameter` | CONV-015; a `true` at the construction site does not say what it asserts | `§557` |

## Suggested order

1. `§623` and `§559` (the two where a divergence is observable).
2. `§553` (pure suppression).
3. `§621` (a field on an existing structure).
4. `§552` (the largest: a post-monomorphisation pass, three lowerers to empty).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Constructor of a class without one: codegen still walks the base chain for an unstamped site (hand-built fixtures) | Not finished | `crates/3-codegen/axle_codegen/src/hir_codegen/read/class/registry.rs` (`site_constructor`), `alloc/heap.rs`, `concurrency/spawn.rs` | §623 |
| Generic builtins dispatch on the type in codegen (`hash_key`, `cmp3`, `sort_key`, `print` coercion); no `HashStrategy` in the tree | Not started | `builtins/hash.rs`, `builtins/cmp3.rs`, `builtins/sortkey.rs`, `builtins/print/coerce.rs` | §552 |
| `signature_return_type` fallback kept in production for test fixtures | Not started | `hir_codegen/functions/return_policy.rs` | §553 |
| Refcount atomicity without a node (closure capture, environment release, `unshare`) | Not started | `ProgramCodegen::refcount_atomicity` | §621 |
| `T \| null` wrap chosen by codegen at five boundaries (`lift_into_slot`) instead of a sema stamp; sema's `lower_into_slot` does not set `NullableWrap` | Not finished | `exit/clean.rs`, `expr/control.rs`, `mem/field.rs`, `stmt/var_decl.rs`, `assignment/assign.rs`, `hir_codegen/types/nullable.rs`, `hir_builder/expr/coerce/into_slot.rs` | §559 |
| `HirStmt` has no identity; desugared forms keep no origin mark | Not started | `crates/0-base/axle_hir/src/stmt/mod.rs` | §882 |
| Ten `bool` payload flags and 23 on `HirFunction` / `HirLocal` / `HirParameter` | Not started | `crates/0-base/axle_hir/src/expr/`, `crates/0-base/axle_hir/src/stmt/` | §557 |
