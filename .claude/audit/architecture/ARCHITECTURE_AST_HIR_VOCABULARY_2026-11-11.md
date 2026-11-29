# AST ↔ HIR vocabulary: one construct, one name

> Snapshot of 11 November 2026. Work to take: ledger `§557`.
> Last review: 2026-11-29

## The finding

The AST names its nodes in full; the HIR abbreviates, and not always in the same way. A reader
who follows a construct from `axle_ast` to `axle_hir` has to translate.

| Construct | AST (`Expression`) | HIR (`HirExprKind`) | Gap |
|---|---|---|---|
| field access | `FieldAccess` | `Field` | suffix |
| safe access | `SafeFieldAccess` | `SafeField` | suffix |
| indexing | `IndexAccess` | `Index` | suffix |
| call | `FunctionCall`, `MethodCall`, `SafeMethodCall` | `Call` (target in `HirCallTarget`) | deliberate merge |
| address | `AddressOf` | `AddrOf` | abbreviation |
| dereference | `Dereference` | `Deref` | abbreviation |
| assignment | `Assignment` | `Assign` | abbreviation |
| compound assignment | `CompoundAssignment` | `Compound` | the HIR name no longer says “assignment” |
| `++` / `--` | `PostIncrement`, `PreIncrement`, `PostDecrement`, `PreDecrement` | `IncDec` | deliberate merge, opaque name |
| sharing | `Share` | `ShareOwned` | HIR precision |
| unsharing | `Unshare` | `TryUnwrapShared` | two verbs for one keyword |
| upgrade of a `Weak` | `Upgrade` | `UpgradeWeak` | HIR precision |
| counter | `RefcountIncrement`, `RefcountDecrement` | `RefcountInc`, `RefcountDec` | abbreviation |
| allocation | `New`, `ArenaAllocate` | `StackAlloc`, `ArenaAlloc`, `HeapAlloc`, `SharedAlloc` | the HIR carries the tier: deliberate |
| size / offset | `SizeOf`, `OffsetOf` | `LayoutQuery` | deliberate merge |
| binary | `Binary` | `ArithBinary`, `CmpBinary`, `LogicBinary`, `BitBinary`, `RangeBinary` | the HIR carries the family: deliberate |

On the statement side, `Drop` (AST) becomes a family (`Free`, `FreeArray`,
`DropOwnedObject`, `DropTraitObject`, `DropEnumPayload`, `DropArray`,
`DropClosureEnv`, `StringFree`, `ReclaimSlot`, `StackDtor`, `MutexDestroy`,
`CloseStdlibHandle`, `CancelFutureHandle`) where three verbs — `Free`, `Drop`,
`Destroy` — and two word orders (`StringFree`, `FreeArray`) name the same action: giving back
what an owner held.

## What is a real gap and what is not

A **merge** or a **precision** is the job of lowering: the HIR knows the tier of an
allocation, the family of an operator, and that four forms of `++` are one single operation.
These lines stay.

An **abbreviation** adds nothing and costs a translation (CONV-039). These lines go: the HIR
takes the AST's word, without the `Access` suffix that the context makes useless on both sides.

| Today | Target, on both sides |
|---|---|
| `FieldAccess` / `Field` | `Field` |
| `SafeFieldAccess` / `SafeField` | `SafeField` |
| `IndexAccess` / `Index` | `Index` |
| `AddressOf` / `AddrOf` | `AddressOf` |
| `Dereference` / `Deref` | `Dereference` |
| `Assignment` / `Assign` | `Assign` |
| `CompoundAssignment` / `Compound` | `CompoundAssign` |
| `RefcountIncrement` / `RefcountInc` | `RefcountIncrement` |
| `Unshare` / `TryUnwrapShared` | `Unshare` |
| `Upgrade` / `UpgradeWeak` | `UpgradeWeak` |
| `IncDec` | `Step` with `StepDirection` and `StepPosition` |
| `StringFree`, `FreeArray`, `MutexDestroy`, … | one verb (`Release…`) and one order (`Release` + object) |

## Constraints of the renaming

- HIR variants are serialised in the stdlib blob by **position**, not by name: a pure rename
  does not change the schema. A reordering or a merge does.
- `axle_internal_lint` derives several lists from the names of `axle_hir`
  (`kind-match-outside-dispatcher`, `hir-fact-call-in-codegen`): they follow on their own.
  `axle_doccheck` holds the names cited in the pages and the comments: they break, which is the
  intended net.
- The `--emit=hir` outputs and the MCP tool `axle_hir` display these names; the expectations of
  the tests that read them move in the same commit.
- One rename per commit, the exhaustive dispatcher doing the rest.

## Information the AST has and the HIR does not keep

| Information | Fate | Should it be kept? |
|---|---|---|
| `unsafe` block | lowered as its statements when it declares nothing, the marker only raising the unsafe depth (`hir_builder/stmt/mod.rs`, `lower_unsafe_block`) | no: only sema uses it |
| named arguments | reordered into positional ones | no for codegen; the LSP re-reads the AST |
| original form of a desugared node (`for-of`, destructuring, interpolation, `?.`) | lost | to keep the day an HIR pass or a diagnostic needs it: an `Origin` enumeration on `HirStmt`, not a comment |
| identity of a statement | `HirStmt` has no id | yes: it is the cause of the tables keyed by the id of a condition |

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Renaming of the abbreviated HIR names (the "Target" table above) | Not started | `crates/0-base/axle_hir/src/expr/mod.rs`, `crates/0-base/axle_ast/src/expression/mod.rs` | §557 |
| `HirStmt` has no identity, and the desugared forms keep no origin mark | Not started | `crates/0-base/axle_hir/src/stmt/mod.rs` (`HirStmt`) | §882 |
