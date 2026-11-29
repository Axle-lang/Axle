# Contract sema↔codegen — Dynamic dispatch (virtual method / trait)

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of dynamic dispatch. Where sema resolves a virtual call (`HirCallTarget::TraitMethod`) and **stamps
the call target** (the row of the table `trait_dispatch_rows[(trait, class)][method_index]`), and how codegen emits the
dispatch. The central question: does Axle have an **in-memory vtable** (a vtable pointer in the header + GEP + indirect
call) or an **RTTI switch** on `__type_id`? Completeness (does every virtual method have a slot? does every reachable
implementer have a row?) and drift (does codegen recompute the slot index — CONV-001?). Read-only audit.

---

## Summary

A structuring fact, to be engraved to remove any ambiguity about the word "vtable": **there is no vtable in memory, no
vtable pointer in the object header, no fat pointer, no indirect call.** Trait dispatch is an **RTTI switch unrolled at
codegen**: the `__type_id` (i32) of the receiver is loaded and a `switch` is made on its tag towards the concrete
`FunctionId` of each implementing class. This tag is no longer `TypeId.0` but `rtti::tag_for_name` of the qualified name of
the class (`rtti_tag.rs`) — an object can be built by one compilation and dispatched by another. `hir_builder/expr/dispatch/calls/traits/trait_dispatch.rs:10`
writes it plainly ("plain object pointer, no fat pointer, zero ABI change"), and `hir_analyses/dispatch/trait_dispatch_rows.rs:11` ("Axle has
no fat pointers … selects the concrete body at codegen via the receiver's runtime `__type_id`"). The "table"
`program.trait_dispatch_rows` is a **compile-time structure** (`HashMap<(TypeId,TypeId), Vec<FunctionId>>`,
`axle_hir/src/program/hir_program.rs:262`) resolved into a switch, not a runtime vtable.

On the three axes of the contract, the result is **sound**:

1. **CONV-001 respected** — codegen reads `trait_dispatch_rows[(trait,class)]` and indexes the row by `method_index`
   (`expr/trait_dispatch.rs:58`, through `read/class/hierarchy.rs:103`; no slot position is recomputed); no recomputation of a slot position.
2. **Completeness on the sema side** — `build_row` publishes a row only if it is *complete* (`row.len() == methods.len()`,
   `axle_hir_facts/src/call/trait_rows.rs:74`); each subclass that inherits an implementation gets its **own** row (test
   `test_trait_dispatch_rows_inherited_impl_populates_subclass`, `hir_analyses/dispatch/trait_dispatch_rows.rs:126`), and a defaulted slot that
   is omitted is filled by the grafted body (`hir_analyses/dispatch/trait_dispatch_rows.rs:160`).
3. **Safety of the default arm** — the codegen `switch` routes an unknown tag to a clean abort via `axle_panic_msg`
   (`expr/trait_dispatch.rs:120-125`), never an LLVM `unreachable` (UB). Empty table → `internal_err` (`expr/trait_dispatch.rs:59-62`).

No **active S1/S2**. The findings are: an **ABI drift channel** carried by the "tag at offset 0" contract, which rests
entirely on the E0609 gate (S3); a bare `method_index: u32`, not a newtype (S3, CONV-016); and a dispatch cost that is
**O(implementers) per site** (S4 perf).

---

## Coverage matrix

| Stage | Fact | Site | State |
|---|---|---|---|
| Sema — slot resolution | receiver peeled → `Trait` ⇒ `trait_method_call` | `hir_builder/expr/dispatch/calls/method.rs:233` then `.../calls/traits/trait_dispatch.rs:39` | ✅ tested before the class path (`method.rs:231-233`) |
| Sema — index | `methods.iter().position(name)` in the `extends` closure | `.../calls/traits/trait_dispatch.rs:134-161` (BFS visited-set) | ✅ index = position in `HirTypeDef::Trait.methods` |
| HIR — target | `TraitMethod { trait_id: TypeId, method_index: u32 }` | `axle_hir/src/expr/call_target.rs:45` | ⚠️ bare `method_index` (F2) |
| Sema — table | `trait_dispatch_rows[(iface, class)] = Vec<FunctionId>` in contract order | `axle_hir_facts/src/call/trait_rows.rs:29` (`build_table`), `hir_analyses/dispatch/trait_dispatch_rows.rs:34-40` (`run`); key via `implemented_trait_closure` (`:63`) | ✅ **pure** derivation: `build_table` returns a fresh table that `run` assigns in one go (`dispatch/trait_dispatch_rows.rs:39`) — stronger than a `clear()`, and it lets `may_throw` call it without reordering the schedule (`:40-52`) |
| Sema — scheduling | `analysis!("trait_dispatch_rows", …)`; invariant asserted | `hir_analyses/schedule.rs:446-448`, order pinned at `:687`; `program/invariants.rs:132-133` | ✅ |
| Codegen — tag load | `load i32` at offset 0 via `cg.header_tag_ptr` (`expr/trait_dispatch.rs:70`, an `Addr::assume`) | `expr/trait_dispatch.rs:68-72` | ⚠️ rests on E0609 (F1) |
| Codegen — dispatch | `switch(tag, default, cases)`; one case per class | `expr/trait_dispatch.rs:96-114` | ✅ sorted order (`read/class/hierarchy.rs:91-114`), deterministic |
| Codegen — table read | `trait_call_arms(method_index)` (CONV-001) | `read/class/hierarchy.rs:103`, called from `expr/trait_dispatch.rs:58` | ✅ no recomputation |
| Codegen — default | `emit_panic_msg` (not `unreachable`) | `expr/trait_dispatch.rs:117-125` | ✅ anti-UB |
| Codegen — unwind poll | `emit_post_call_unwind_check` on the merge, **gated** on `any_case_throws` | `expr/trait_dispatch.rs:131-134` | ✅ the reachable callees are exactly `rows`, each queried through the same `may_throw` stamp as the direct call path |

---

## Findings

> The dispatch row too short for its `method_index` is a typed refusal (`TRAIT_DISPATCH_ROW_TOO_SHORT`,
> `read/class/hierarchy.rs`); the tag read goes through `header_tag_ptr`, which remains an `Addr::assume`, so a weakening of E0609 still miscompiles.


### [S3] F1 — The contract "tag at offset 0" rests entirely on E0609

**Problem.** The `__type_id` is loaded at offset 0 of the receiver pointer through `cg.header_tag_ptr` (`trait_dispatch.rs:70`),
which is only sound if every trait implementer is a "header" class whose tag is the head word at index 0 — guaranteed by the
sema gate E0609 (`trait_conformance` forbids a *throwable* class, whose tag is *trailing*, from implementing a trait —
`types/rtti_tag.rs:127-137`, `expr/trait_dispatch.rs:7-12`).

**Why.** The RTTI `is` (`expr/rtti.rs:87-104`) takes the cautious route: it routes a class-typed receiver through
`tag_pointer` → `tag_slot_ptr` (which handles the *trailing* tag of a throwable) and reads offset 0 only for a *trait*
receiver. Trait dispatch, for its part, relies on the offset-0 reading for **all** receivers. If E0609 were lifted or
weakened (for example allowing an exception to implement a trait for pattern matching), or if the header layout changed,
the tag read would pick the `message` field (offset 0 of a throwable) instead of the tag → **wrong body selected, silent
miscompile**. The contract is therefore carried by a distant gate, not by a local assertion.

**Fix.** Document explicitly the offset-0 ↔ E0609 dependency as a coupling invariant (done: the `expr/trait_dispatch.rs`
module doc and `header_tag_ptr` state the coupling, and `hir_checks/traits/trait_conformance.rs:56` traces it on the E0609 side; the defensive routing below is still open). Defensive alternative: also route trait dispatch through
`tag_slot_ptr` when the receiver is class-typed (zero cost, aligns both tag readers on the same owner of the offset). To be
arbitrated by the architect (the shortcut is an ABI choice).

**Ref.** `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs:68-72`;
`crates/3-codegen/axle_codegen/src/hir_codegen/types/rtti_tag.rs:127-137`; `crates/3-codegen/axle_codegen/src/hir_codegen/expr/rtti.rs:87-104`.

### [S3] F2 — `method_index: u32` bare (no newtype) on the virtual target

**Problem.** `HirCallTarget::TraitMethod { trait_id: TypeId, method_index: u32 }` (`call_target.rs:45`) carries the slot index
as a raw `u32`. Compare the sister variant `Method { class, method: MethodId }` (`call_target.rs:35`), which uses the
`MethodId` newtype. No `MethodIndex`/`SlotIndex` newtype exists in `axle_hir/`.

**Why.** CONV-016 requires a newtype for every identifier, to prevent silent inversion. The risk is mitigated here (the
index is bounded at read by `fids.get(...)` → `None`), but a wrongly computed `method_index` does not break the Rust
compilation: it produces an absent row or a wrong `FunctionId`. The virtual call target — the most critical datum of
dispatch — does not have the type protection that sema applies elsewhere.

**Fix.** Introduce `MethodIndex(u32)` (or reuse a slot newtype) on `TraitMethod`, and index `HirTypeDef::Trait.methods` /
`trait_dispatch_rows` rows through this type. Low cost, aligns with CONV-016.

**Ref.** `crates/0-base/axle_hir/src/expr/call_target.rs:35,45`.

### [S4] F3 — Dispatch O(implementers), unrolled per call site

**Problem.** Each trait-call site emits a `switch` with *one branch per implementing class* (`expr/trait_dispatch.rs:96-114`),
with a block, a `resolve_function` and a `call` per implementer (`:100-113`). There is no O(1) dispatch (no indirect jump
through a pointer). For a trait with N implementers called at M sites, the code emits about N·M blocks.

**Why.** LLVM folds the switch into a jump table under `-O1+`, so the runtime cost is acceptable; the cost lies mostly in
**IR size / compile time** and in scalability (a "popular" trait inflates every site). It is the explicit trade-off of the
choice "no fat pointer" (`trait_dispatch_rows.rs:4-12`). To be documented as a known property, not as a bug.

**Fix.** No action required (design assumed). If scalability becomes a topic, the path is a true in-memory vtable (a pointer
in the header) — an architectural decision, outside the scope of this audit.

**Ref.** `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs:96-114`.

---

## Drift channels

| # | Fact stamped by sema | Read by codegen | Risk if divergent | Guard |
|---|---|---|---|---|
| D1 | `trait_dispatch_rows[(iface,class)][method_index]` (contract order, `axle_hir_facts/src/call/trait_rows.rs:59-75`) | `fids.get(method_index)` without recomputation (`read/class/hierarchy.rs`) | wrong `FunctionId` called | shared order `HirTypeDef::Trait.methods`; test `test_trait_dispatch_rows_in_contract_order` (`hir_analyses/dispatch/trait_dispatch_rows.rs:102`) ✅ |
| D2 | `__type_id` i32 at offset 0 for a non-throwable class (E0609 guarantees the implementer is a header class) | tag read at offset 0 through `header_tag_ptr` (`trait_dispatch.rs:70`) | tag shifted (exception header) → wrong body | E0609 (`trait_conformance`) — **distant**, no local assertion (F1) |
| D3 | implementers' closure = `implemented_trait_closure(class)` including super-traits (`trait_dispatch_rows.rs:63`) | `filter(tid == trait_id)` on the key (`read/class/hierarchy.rs`) | subclass / super-trait without a row → default → abort | one row per subclass tested (`hir_analyses/dispatch/trait_dispatch_rows.rs:126`); completeness `row.len()==methods.len()` (`axle_hir_facts/src/call/trait_rows.rs:74`) ✅ |

The hottest channel is **D2**: it is the only one where a drift (here, an evolution of the E0609 gate or of the header layout)
would produce a miscompile with no exhaustiveness check in Rust and no local assertion to catch it.

---

## Prioritised synthesis

| Prio | ID | Sev. | Subject | Action |
|---|---|---|---|---|
| 1 | F1 / D2 | S3 | tag read at offset 0 coupled to E0609 without a local assertion | the coupling is documented on both sides; consider routing trait dispatch through `tag_slot_ptr` |
| 2 | F2 | S3 | `method_index: u32` bare vs the `MethodId` newtype elsewhere | introduce `MethodIndex(u32)` (CONV-016) |
| 3 | F3 | S4 | dispatch O(implementers) unrolled per site | none (design assumed "no fat pointer") |

**Healthy points not to regress:** no vtable in memory — dispatch = RTTI switch; codegen reads `trait_dispatch_rows` without
recomputing the index (CONV-001); complete rows guaranteed by sema, subclasses and grafted defaults covered; the default arm
is a clean abort (not `unreachable`); the switch order is sorted and deterministic (reproducible build).

**Verdict: APPROVED** (solid contract; 2×S3, 1×S4 remaining, all latent or documentary — the channel D2 deserves a local
assertion is still open; the coupling note on E0609 is in place).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `method_index` is a bare `u32` in `HirCallTarget::TraitMethod` (no `MethodIndex` newtype, CONV-016) | Not started | `crates/0-base/axle_hir/src/expr/call_target.rs` | §15.8 |
| The offset-0 tag read rests on E0609 with no local assertion (`header_tag_ptr` is an `Addr::assume`) | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/types/rtti_tag.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs` | needs ledger |
