# Perf codegen — Emission of the `match` `switch` (jump table vs `br` cascade)

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — does a dense `match` over integers or enum tags become an LLVM `switch` (jump table)
or a cascade of comparisons `icmp eq + br`?

Read-only audit. Scope: `expr/match_expr.rs` + `expr/match_pattern.rs` + `expr/match_enum.rs` (the value-producing `match`),
`stmt/drop_enum.rs` and `expr/trait_dispatch.rs` (the consumers of the kernel `TagSwitch`; `alloc/trait_drop.rs` and `exceptions/exit_release.rs` consume it too), and the
primitive `FnBuilder::switch` (`axle_codegen_kernel/src/builder/ops.rs:89`). Sites whose gain depends on a
bench: **(to be confirmed)**.

---

## Summary

Axle has **two inconsistent dispatch regimes**:

1. **A real LLVM `switch`** is emitted at four sites, all through the kernel's `TagSwitch` engine:
   - `stmt/drop_enum.rs:117` — destruction dispatch by enum tag;
   - `expr/trait_dispatch.rs:77` — method dispatch by `__type_id` (RTTI);
   - `alloc/trait_drop.rs:115` and `exceptions/exit_release.rs:112` — the trait-object drop and the exit release.
   Each opens a `TagSwitch` (`axle_codegen_kernel/src/tag_switch.rs`), which emits one `switch`; the backend turns it into a jump table or a binary
   tree according to density, for free.

2. **A cascade `icmp eq + cond_br`** for the **value-producing** `match` (the `match` the user writes).
   `pattern_matches` (`expr/match_pattern.rs:87`) returns an `i1` per arm, and `lower_arm`
   (`match_expr.rs:92`) chains `cond_br(matches, on_match, next)` (`match_expr.rs:120`) arm after arm. A `match` on N integer literals or N enum tags →
   **N sequential comparisons**, never a jump table.

This is the central asymmetry: the hottest dispatch path of a compiler (opcode interpreter, AST walk, lexer)
is O(n) branches, whereas the O(1) tool — the `TagSwitch` engine — already exists and is used for the drop.

---

## Findings

### [S1] — `match` over dense literals/tags lowered as an O(n) cascade, not a `switch`
**`expr/match_expr.rs:56-120` ; `expr/match_pattern.rs:87` ; `expr/match_enum.rs:46-63`**

`match_expr` loops over the arms (`lower_arm`, `match_expr.rs:92`) and emits, for each, an `icmp eq` (via `match_int_eq` `match_pattern.rs:299` for a
literal, `match_enum_variant` `match_enum.rs:46` for an enum tag) followed by a `cond_br` (`match_expr.rs:120`). For
`match op { 0 => …, 1 => …, …, 31 => … }` (32 opcodes), the IR contains 32 `icmp`/`br` in a chain: arm 31
costs 32 comparisons.

- **Problem.** O(n) comparisons + n badly predicted branches instead of an O(1) indirect jump through a
  jump table. LLVM's `SimplifyCFG` sometimes rebuilds a `switch` from a chain of `icmp-eq-against-constant on
  the same value` ("switch formation"), but **only** if the arms have neither binder, nor guard, nor composite
  pattern — yet the arm lowering binds a binder in an entry-block alloca (`bind_binder_local`, `match_pattern.rs:227`),
  handles guards (`match_expr.rs:112-125`), or-patterns (`match_or`, `match_pattern.rs:248`), ranges
  (`match_int_range`, `:340`) and structs (`match_struct`, `:180`), plus `match_null_literal` (`:284`),
  `match_string_literal` (`:323`) and `match_const_eq` (`:386`). These forms **block** the reformation; the cascade stays.
- **Why.** Tag dispatch is the hot loop of an interpreter/tokenizer; going from O(n) to O(1) through a jump
  table is the broadest structural gain of the whole codegen audit.
- **Fix (sema side).** Sema knows the shape of every arm. Stamp on the `Match` node a "dense dispatch" fact:
  *all* arms are patterns with a single discriminant (integer literal / bool / char / enum tag without a
  binder beyond the payload), without guard, with distinct discriminants. Codegen reads this bit and emits
  one `TagSwitch` over the scrutinee or its tag — **the same engine as `drop_enum` already** — with a
  block per arm, letting the backend build the jump table. Arms with a payload/binding remain handled in each
  case block (the `switch` routes, the block destructures). No stamp of this kind exists today: nothing in
  `crates/2-sema/axle_sema/src` names a dense dispatch or a jump table.
- **Ref.** `match_expr.rs:56-120` (cascade dispatcher); contrast `stmt/drop_enum.rs:117` and
  `expr/trait_dispatch.rs:77` (switch already in place); kernel `axle_codegen_kernel/src/tag_switch.rs` (the
  engine) and `builder/ops.rs:89` (the primitive, which type-checks each case).

### [S3] — The enum `match` does not share the `switch` of the enum drop
**`expr/match_enum.rs:46-63` vs `stmt/drop_enum.rs:117`**

`match_enum_variant` (`:46`) does one `int_compare(IntCmp::Eq, tag, disc, LL_MATCH_EQ)` per arm
(`:63`) — the same cascade — whereas the **drop** of the same enum, on the same tag, uses a `switch`
(`drop_enum.rs:117`). Two paths for the same `{ tag, storage }`.

- **Problem.** Inconsistency: a `match e { Variant0 => …, … }` over an enum with dense discriminants compares
  O(n) tags, whereas its destruction is O(1).
- **Fix.** The "dense dispatch" fact of [S1] directly covers the enum case: extract the tag once
  (`unwrap_enum_tag`) and `switch` on it, each case doing the existing `bind_enum_payload`.
- **Ref.** `expr/match_enum.rs:46-63`; `stmt/drop_enum.rs:117`.

### [S3] — Cascade + merge slot: double memory cost on the hot `match`
**`expr/match_expr.rs:66-67, 168`**

Beyond the cascade, each `match` allocates a `merge_slot` in the entry block (`cg.entry_slot`, `:67`) and stores the result per arm
before reloading it (`:86`, `:168`). In a `switch` regime, the jump table +
block-per-case structure seals naturally into a `phi`, removing both the cascade **and** the memory merge.

- **Fix.** Moving to `switch` of [S1] makes the merge phi-able; treat both together.
- **Ref.** `match_expr.rs:66-86, 168`.

### [S4] — `switch` for dispatch without a density hint (delegated to LLVM, OK)
**`stmt/drop_enum.rs:117` ; `expr/trait_dispatch.rs:77`**

The existing `switch`es carry no density information; this is **correct** — LLVM chooses jump table vs
binary tree vs lookup table according to the density of the cases itself. No action; noted for
completeness (do not believe there is a gap).

---

## Prioritised synthesis

| # | Severity | Site | Finding | Fix | Sema fact |
|---|---|---|---|---|---|
| 1 | S1 (L) | `match_expr.rs:56-120` | dense `match` in an O(n) `icmp/br` cascade | emit one `TagSwitch` (engine already there) | "dense dispatch" stamp on `Match` |
| 2 | S3 (M) | `match_enum.rs:46-63` | enum match in cascade ≠ enum drop in switch | same stamp, `switch` on the tag | same as #1 |
| 3 | S3 (M) | `match_expr.rs:66-168` | memory merge in addition to the cascade | phi via the switch structure | same as #1 |
| 4 | S4 (—) | `drop_enum.rs:117` | switch without density | nothing (LLVM decides) | — |

**Verdict.** Finding [S1] is the **most profitable of the codegen campaign**: the value-producing `match` —
the hottest dispatch of a compiler — is lowered as an O(n) cascade that `SimplifyCFG` cannot reform as soon as
an arm has a binder, a guard or a composite pattern, whereas the `switch` primitive producing an O(1) jump
table **already exists** and serves the enum drop and the trait dispatch. Only a sema fact "all arms are
distinct discriminants without guard" is missing, to route codegen to a `TagSwitch`. Findings 2 and 3 fall
with the same stamp. To be attacked first; measure on an opcode dispatch (`axle bench`) before and after.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Dense `match` over integers or tags: a sema "dense dispatch" stamp that codegen reads to emit one `switch` | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs` (cascade), `crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs` (`switch`), `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/mod.rs` (stamp) | §890 |
| The enum `match` does not share the `switch` of the enum drop | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs` | §890, §920 |
| The per-match merge slot could be a `phi` once the dispatch is a `switch` | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs` (`MatchLayout`) | §890 |
