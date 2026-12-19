# Contract sema↔codegen — Slot class / memory tier

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of the slot class / memory tier (stack/heap/arena/shared) on the `HirLocal` side, read by codegen alloc.
**Angle: completeness of the stamp** — does every binding that reaches codegen carry a resolved tier, or can codegen see a
default/unresolved value and mis-allocate? Distinct from the sprint-11 record `CONTRACT_ALLOC_TIER` (which treated the routing
dispatch by expression variant). CONSOLIDATION — no edit.

---

## Summary

The "completeness" angle first reveals that **the premise is architecturally inverted**: there is **no `tier` field on
`HirLocal`**. The stack/heap/arena/shared decision lives on the **allocation expression** (the variant
`HirExprKind::StackAlloc / ArenaAlloc / HeapAlloc / SharedAlloc`, plus `HirAllocStrategy` as a sub-field) and, secondarily,
on the **type** (`HeapOwned → Heap`, `HeapShared → Shared`, `ArenaRef → Arena`; `crates/0-base/axle_hir/src/ty/tier.rs:337-341`). `HirLocal` only carries
a `slot_class` (`Direct`/`Alloca`, `crates/0-base/axle_hir/src/program/model/binding.rs:238`) — an **orthogonal axis** (SSA register vs entry alloca), not the tier.
The failure mode the lens feared ("a local reaches codegen with an unresolved tier → mis-allocated") therefore does not have
the assumed shape.

Completeness is **safe by default**: the unresolved tier by default is **Heap / `LibcUnzeroed`** (`crates/0-base/axle_hir/src/program/model/alloc_strategy.rs:68-73`),
always correct (never a use-after-free), only slower. Promotion (`escape/promoter.rs`) only **descends** `HeapAlloc →
StackAlloc` for the provably non-escaping subset; it never ascends. The `slot_class` default is `Alloca` (conservative). A
local the analysis never touched is allocated on the heap — correct.

The **only real risk** (S2, content today) is a **deliberate kind-versus-type divergence** on the stack-promoted locals: the
promoter keeps the type `HeapOwned` while rewriting the expression to `StackAlloc` (`promoter.rs:151-158`). So
`alloc_tier(expr) = Stack` **contradicts** `type_tier(type) = Heap` by design. Any consumer that would re-derive the tier
from `HirType::type_tier()` instead of the expression variant would mis-classify a stack-promoted value as heap → a wild
`free()` on an alloca (UB). Codegen and `drop_insertion` read the expression variant today (safe), but this is the fact to
pin down.

---

## Coverage matrix

| Axis / stamp | Where it lives | Producer (sema) | Codegen consumer | Safe default? |
|---|---|---|---|---|
| **Tier** (Stack/Arena/Heap/Shared) | `*Alloc` expression variant + `HirAllocation.strategy` | `escape::promote_stack_allocations` / `promote_arena_allocations` (`escape/mod.rs:195,231`); `alloc_routing::run` (`hir_analyses/memory/alloc_routing/mod.rs:31`) stamps the strategy | dispatcher by kind (`hir_codegen/expr/dispatcher.rs:151-154`); `tier_resolver::resolve_tier` (`hir_codegen/alloc/tier_resolver.rs:60`) | ✅ default `HeapAlloc`/`LibcUnzeroed` (never UAF) |
| **Tier** (secondary) | `HirType::{HeapOwned,HeapShared,ArenaRef}` | builder / ownership | `type_tier()` (`crates/0-base/axle_hir/src/ty/tier.rs:337-341`) | ⚠️ **not** authoritative after stack promotion (F1) |
| `slot_class` (`Direct`/`Alloca`) | `HirLocal.slot_class` / `HirParameter.slot_class` | `hir_passes::memory::slot_class::run` (`slot_class/mod.rs:45-52`) | `stmt/var_decl.rs:43-54`; `functions/bind_params.rs:50` | ✅ default `Alloca` (correct form) |
| `HirAllocStrategy` (calloc/malloc/huge/…) | `HirAllocation.strategy` | `alloc_routing` (post-condition: every site has a non-default strategy, `hir_analyses/memory/alloc_routing/mod.rs:11-12`) | `tier_resolver.rs:60` (alloc/free symbols) | ✅ default `LibcUnzeroed` |

**There is no tier to mirror in `EmitState`** (CONV-004 does not apply), since there is no per-local tier field.
`hir_codegen/ctx/local_index.rs` / `hir_codegen/ctx/emit_state.rs` index the sema stamps (`slot_class`, `owns_ffi_string`, …) without duplicating them.

---

## Findings

> **Re-verified on 14 September 2026.** F1/D1 reduces to its residue: the kind-versus-type divergence on a stack-promoted
> allocation is intact and intended, but the clause "undocumented, not pinned" is dead — `HirType::type_tier` carries a section
> "What this cannot answer" that states the rule in the terms of this record ("A caller deciding **what to emit** must
> therefore read the node, never this"), and the only reader outside tests is the LSP hover, exactly the "describe, do not
> decide" exemption it carves out. What remains is that no mechanism prevents a future re-derivation.


### F1 — Kind-versus-type divergence on stack-promoted values: the type is NOT an authoritative tier source (S2, content)
`escape/promoter.rs:151-158` rewrites `HeapAlloc → StackAlloc` **while keeping the type `HeapOwned`** ("Type annotation is
intentionally kept as HeapOwned: codegen dispatches on kind, not ty"). Result: for a stack-promoted local, `alloc_tier()`
(expression) = `Stack` but `type_tier()` (type) = `Heap` — the two sources diverge **by design**. Today this is contained:
- codegen dispatches on the **kind** (`hir_codegen/expr/dispatcher.rs:151-154`);
- the free path also reads the kind (`hir_analyses/memory/alloc_routing/strategy.rs:66` matches `value.kind`; `buffer_drop` / `tier_resolver`
  refuses storage-only tiers with `internal_err`, `tier_resolver.rs:69-72`);
- `drop_insertion` reads the kind.

But any future site (a new pass, a new lowerer) that would re-derive the tier through `HirType::type_tier()` would mis-classify
a stack-promoted value as heap → would emit a `free()`/dtor on a frame alloca → **UB** (double release / stack corruption).
This is the sharpest CONV-001 channel of the domain: *the type of a local is not a valid tier source after promotion — only the
allocation expression variant is*. To be pinned and protected (ideally a single helper `tier_of(alloc_expr)` with no
`type_tier` overload reachable on this path).

### F2 — Completeness safe by default: the unresolved is Heap, not Stack (info, reassuring)
`HirAllocStrategy::default() = LibcUnzeroed` (`crates/0-base/axle_hir/src/program/model/alloc_strategy.rs:68-73`, "the most conservative strategy — always correct, not
always fastest") and the builder emits `HeapAlloc` by default. Promotion only **descends** what it proves non-escaping
(`promoter.rs:128` `is_promotable`); it never ascends. `escape_promote` is a schedule toggle with default `true`
(`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs:31` field, enabled by the `all()` preset at `:130`, tested `:284-287`), scheduled in the pre-check phase well before codegen. Even when disabled, the Heap
default holds. So a local the analysis misses is over-allocated (heap) rather than mis-allocated (escaping stack) — **the
inverse** of the UAF risk of the lens. Completeness is not a safety hole here.

### F3 — `slot_class`: completeness and the `Alloca` default (info)
`slot_class::run` (`hir_passes/memory/slot_class/mod.rs:45-52`) visits **all** functions and lambdas and only **descends** `Alloca → Direct` for
the bindings that are not mutated / not address-taken **and** SSA-compatible (`apply_locals:85`, `!l.ty.fits_in_ssa_value() ⇒
Alloca`). The `Alloca` default (`crates/0-base/axle_hir/src/program/model/binding.rs:26`) is the correct form. On the codegen side, `var_decl.rs:43-44` falls back on
`Alloca` for a local absent from the table ("match-arm binders never go through var_decl") — safe. A local minted late
(`LocalMinter::fresh`, `hir_passes/temp_local.rs:80`, `drop_insertion`, `refcount_balance`, `auto_vectorize`) is born with
`..Default::default()` ⇒ `slot_class: Alloca`, and its tier follows the initialising expression (walked by `alloc_routing` over
the whole body). No orphan local without a tier.

### F4 — Codegen forces `Alloca` on owned `AxleString` locals: reading two stamps, not re-deriving (S4)
`var_decl.rs:54`: `if matches!(slot_class, SlotClass::Direct) && ownership == FfiStringOwnership::NotOwned { … Direct … }` — codegen **overrides** a `Direct`
stamped by sema into `Alloca` when `owns_ffi_string` (another sema stamp) is true, because the exit free path needs a stable
pointer. It is a **combination of two sema facts** (`slot_class` + `owns_ffi_string`), not a re-derivation of the HIR shape —
compliant with CONV-001 in spirit. Vigilance note: the rule "owned-string ⇒ Alloca" is coded on the codegen side; if sema one
day guaranteed `slot_class == Alloca` for every `owns_ffi_string`, this override would become dead (to be consolidated then into
a single sema decision).

### F5 — No panic; typed refusal of storage-only tiers (info)
No `panic!`/`unwrap`/`unreachable!`/`TypeId::new(0)` in `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/` (grep clean).
`tier_resolver.rs:69-72` refuses `StackAlloca | ArenaBump | StdlibFfiHandle` (tiers with no pair of runtime symbols) through
`internal_err(msg::TIER_RESOLVER_NON_HEAP_STRATEGY)` rather than a silent collapse towards libc. CONV-023 OK.

---

## Drift channels

| # | Channel | Mechanism | Severity | Mitigation |
|---|---|---|---|---|
| D1 | `alloc_tier(expr)` ↔ `type_tier(type)` on stack-promoted values | the promoter keeps `HeapOwned` but rewrites the expression to `StackAlloc` (`promoter.rs:151-158`) | S2 (content) | all current readers (codegen, free, drop_insertion) read the **kind**; the type is never consulted for the tier on this path |
| D2 | Heap/LibcUnzeroed default ↔ escape pass not run | promotion only descends what is proven non-escaping | (safe) | default = Heap (over-allocation), never an escaping Stack |
| D3 | sema `slot_class` ↔ codegen override for owned strings | codegen forces `Alloca` combining two sema stamps | S4 | reading stamps, not re-deriving; the rule is isolated at `var_decl.rs:54` |

---

## Synthesis

- **S1:** none. The default unresolved is Heap (safe); codegen dispatches on the allocation expression variant and refuses
  storage-only tiers typed at the resolver.
- **S2:** **F1/D1** — a **deliberate** kind-versus-type divergence on stack-promoted values: the `HeapOwned` type is not a valid
  tier source after promotion. Contained today (every reader reads the kind), but any future re-derivation through
  `type_tier()` on this path would be a miscompile (free on an alloca). This is the fact to protect.
- **S4:** **F4/D3** the codegen override for owned strings (a combination of stamps, compliant but to consolidate one day on the
  sema side).

**Verdict:** contract **respected**, and completeness is a **non-problem** in the feared sense: there is no per-local tier field
to leave unresolved, and the allocation default is Heap (safe). The only structural debt is the intentional kind-versus-type
divergence (F1): to be written in bold — *dispatch on the allocation expression variant, never on `HirType::type_tier()`, for
any choice of tier after promotion*.

**Confidence:** high — the `Tier` / `HirAllocStrategy` enum, the absence of a tier field on `HirLocal`, the passes
`escape` / `alloc_routing` / `slot_class`, and the codegen readers (dispatcher, `tier_resolver`, `var_decl`, `bind_params`) all
traced on the code.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| The tier of a stack-promoted value is pinned only by a comment: no single helper `tier_of(alloc_expr)` guards the path against `type_tier()`; the owned-string `Alloca` override is codegen-side | Not started | `crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/var_decl.rs` (the override), `crates/0-base/axle_hir/src/ty/tier.rs` | §899 |
