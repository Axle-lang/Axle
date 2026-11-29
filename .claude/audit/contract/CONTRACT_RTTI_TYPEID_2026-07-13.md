# Contract sema↔codegen — RTTI / TypeId at run time

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of run-time RTTI (`x is T`, `x as T`). How sema computes subtyping
(`assignability::is_subclass_of`) and how codegen materialises it at run time (load of `__type_id`, comparison
with an *accept set*). Angle: is the subtyping relation read at run time **stamped by sema** (CONV-001) or
**re-derived by codegen**? Is `MAX_INHERITANCE_DEPTH` really shared (CONV-007)? Is the `as` (downcast) **checked**
at run time or does it trust a static proof? The sentinel `TypeId(0)` (CONV-025)?

---

## Summary

**Central finding (it corrects any intuition of a "runtime table of parents"): there is NO `parent_of[type_id]` table
emitted and no chain walked at run time.** The subtyping relation for `is`/`as` is **entirely unrolled at codegen**:
the check loads the `__type_id` tag (i32) and compares it against an *accept set* of concrete `TypeId`s, a disjunction
`(tag == c1) || (tag == c2) || …` (`expr/rtti.rs:51-89`). LLVM folds the chain into a switch/icmp under `-O1+`.

Three solid facts:

1. **`MAX_INHERITANCE_DEPTH` really shared (CONV-007 ✅).** A single SSOT L1 (`axle_common/src/limits.rs:26`, `= 64`), read by
   sema (`crates/2-sema/axle_sema/src/hir_builder/passes/inheritance_check.rs:87`, `field_layouts.rs:78`) **and** by the `axle_hir` hierarchy walk (`crates/0-base/axle_hir/src/program/query/hierarchy.rs:56`). Codegen no longer reads it: its run-time walk was removed.
2. **Sentinel `TypeId(0)` neutralised (CONV-025 ✅).** An `is`/`as` on a non-user type is **rejected** in sema rather than
   falling back to a sentinel id (`type_ops.rs:257`, "rejected here rather than falling back to a sentinel id that would
   silently reference whichever type occupies slot 0"). The run-time stamp always writes the tag of the most derived type
   after the constructor — `rtti::tag_for_name` of the qualified name for a normal class, no longer `ty.0` since the tag must
   survive from one compilation to another — (`rtti_tag.rs:158-188`: `stamp_tag` and `rtti_tag_value`, called from `alloc/heap.rs:212` and the spawn path in
   `concurrency/thunk.rs`) → no "0, not initialised" tag. The stamp is not *unconditional*: it is gated on
   `class_carries_tag` (`rtti_tag.rs:68`, `class_carries_tag`), so it is omitted exactly where the layout omits the slot (see D7).
3. **Single-source placement of the tag.** `rtti_tag.rs` alone holds the offset — **three** families, not two: leading@0 for a
   normal class, trailing for a throwable, and **no slot** for a monomorphic class (`rtti_tag.rs:1-35`). The decision
   "header kept or not" has a single reader, `read::class::keeps_rtti_header` (`read/class/policy.rs:20`), which serves both the
   layout (`decl_types.rs:240`) and the addressing (`rtti_tag.rs`), so the two cannot diverge. `is` on a class receiver
   routes through `tag_slot_ptr` (handles the trailing tag), `is`/dispatch on a polymorphic receiver reads offset 0, safe by
   E0609 (a throwable cannot implement a trait).

The accept set of the three forms of `is` used to have **different sources**, which was the main finding: `is Trait`
**reads** `trait_impl_closure` (sema-stamped, CONV-001 ✅); the exception catch **reads** `subclass_closure` (sema-stamped,
CONV-001 ✅); and `is Class` (normal class) now reads the sema-stamped descendants of `ClassFacts` (see the note below).
A second finding: the **`as` (downcast) is not checked at run time** (S3, full trust in the static `is` proof).

---

## Coverage matrix

| Form | Accept set | Source | CONV-001 | Ref |
|---|---|---|---|---|
| `x is Trait` | closure of the concrete implementers | **sema-stamped** `trait_impl_closure` | ✅ reads | `rtti.rs:109-116`; `hir_codegen/read/class/hierarchy.rs:45`; field `axle_hir/src/program/hir_program.rs:284` |
| `catch(E)` (exception dispatch) | `{E} ∪ subclasses(E)` | **sema-stamped** `subclass_closure` | ✅ reads | `axle_hir/src/program/hir_program.rs:250`; `queries.rs:63-70` |
| `x is Class` (normal) | `{C} ∪ descendants(C)` | **sema-stamped** `ClassFacts::descendants` (stamped for all classes) | ✅ reads | `hir_codegen/expr/rtti.rs:123-133`; `axle_hir/src/program/facts/class_facts.rs:90` |
| `is_subclass_of` (static, sema) | bounded walk of the `base` chain | `types[].base` (sema) | n/a | `assignability/mod.rs:100-118` |
| tag placement | leading@0 / trailing | `rtti_tag.rs` (single) | ✅ | `rtti_tag.rs:1-35`, `rtti_tag.rs:58-96` |
| `MAX_INHERITANCE_DEPTH` | bounds the walks | `axle_common::limits:26` | ✅ shared by sema and `axle_hir` | `inheritance_check.rs:87` / `hierarchy.rs:56` |
| tag stamp | `tag_for_name` of the most derived type | post-constructor, gated on `class_carries_tag` | ✅ | `rtti_tag.rs:158-188` |

---

## Findings

> **Re-verified on 14 September 2026.** F2 reduces to its sample half: the open question — a reassignment between the `is`
> and the `as` — is settled, the narrowing is keyed on `Local`/`Param` and `TypeScope::clear` drops it at the reassignment
> (pinned by `clear_reassign_drops_narrowing_across_frames`). What is missing is the `compile_fail` that exercises it.
> On the descendants: the landing site now exists — `ClassFacts::descendants` carries the exact semantics of the fix
> (the `is Class` accept set reads it, `rtti.rs:123-133`).


### [S3] F2 — The `as` (user downcast) is not checked at run time: full trust in the static `is` proof

**Problem.** A downcast `x as Derived` between related classes emits **no tag check at run time**: sema requires a static `is`
proof (`downcast_without_is_proof`, `type_ops.rs:132`) and, once the proof is obtained, the `as` becomes a pointer
**re-interpretation** (opaque pointers make the reinterpret free). Safety rests entirely on the **dataflow of the `is` proof
analysis** of sema. (Note of this audit: codegen refuses a `CastKind::Downcast` with `DOWNCAST_NEEDS_RTTI`,
`expr/casts.rs:99`, and sema constructs no `CastKind::Downcast` in the grep; the proven downcast therefore reaches codegen
under another cast kind — to be traced, UNSURE.)

**Why.** Unlike `is` (which tests the tag at run time), the `as` trusts the static guarantee. If the `is` proof analysis were
**incomplete or unsound** (a path where the proof is taken as valid while the real flow can bring another concrete class —
for example a reassignment between the `is` and the `as`, aliasing, an uncovered branch), the `as` would re-interpret a
pointer of a **wrong concrete class** → type confusion (access to nonexistent fields/vtable) → corruption. The run time has
no safety net.

**Current mitigation.** The risk is confined to the robustness of the sema `is` proof — an unproven downcast is rejected at
compile time (`type_ops.rs:125-135`, `downcast_without_is_proof` / `cast_unrelated_classes`), so the exposure depends on the
soundness of that dataflow, not on a codegen defect. It is an assumed "statically safe" contract, not an active bug.

**Fix.** To confirm: what is the scope/robustness of the `is` proof analysis against a reassignment between the `is` and the
`as`, or an `is` on an alias? If that robustness is not locked by `compile_fail` samples (a downcast "proven" but invalidated by
a reassignment), add them. Defensive option (run-time cost): under a debug mode, emit a tag check at the `as` that aborts on
mismatch (mirror of the default arm of trait dispatch).

**Ref.** `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/type_ops.rs:125-135` (the `is` proof and its refusal), `:241` (`type_check`).

### [S4] F3 — `reaches()` bound: consistency depends on the sema guarantee "depth ≤ 64"

**Problem.** The run-time `reaches()` walk that used to sit in codegen is gone: `is Class` reads the stamped `ClassFacts::descendants`. `is_subclass_of` (`assignability/mod.rs:100-118`) and the sema walks bound theirs by
`MAX_INHERITANCE_DEPTH` (64). A class legitimately related to `target` but beyond depth 64 would be **excluded** from the accept
set → `is` would wrongly return `false`.

**Why.** Not reachable: the sema inheritance check (`inheritance_check.rs`) rejects a depth above 64, so no valid hierarchy
exceeds the bound. The consistency of `is`/`is_subclass_of` therefore holds through the **same** shared bound (CONV-007)
applied to the **same** limit upstream. Verified sound, noted for completeness — the correctness rests on the coupling
"bound of the walk == limit rejected by the inheritance check".

**Fix.** None. The sharing of `MAX_INHERITANCE_DEPTH` between the inheritance check, `is_subclass_of` and the RTTI walk is
exactly what makes the truncation harmless.

**Ref.** `crates/2-sema/axle_sema/src/assignability/mod.rs:100-118`; `crates/0-base/axle_hir/src/program/query/hierarchy.rs:56`;
`crates/0-base/axle_common/src/limits.rs:26`.

---

## Drift channels

| # | Relation | Sema source | Codegen source | Risk if divergent | Status |
|---|---|---|---|---|---|
| D1 | descendants(`C`) for `is Class` | `ClassFacts::descendants` (sema-stamped for all classes) | read (`rtti.rs:123-133`) | wrong accept set → `is` miscompile | **Sound** ✅ (CONV-001); the earlier re-walk of `class_bases` is gone (grep: no `collect_descendants` in codegen) |
| D2 | trait implementers for `is Trait` | `trait_impl_closure` stamped | reads (`rtti.rs:109-116`) | — | **Sound** ✅ (CONV-001) |
| D3 | exception subclasses for `catch` | `subclass_closure` stamped | reads (`queries.rs:63-70`) | — | **Sound** ✅ (CONV-001) |
| D4 | tag offset (leading@0 vs trailing) | `class_is_throwable` stamped | `rtti_tag.rs` (single) | tag read at the wrong offset | **Sound** ✅ (single owner + E0609) |
| D5 | validity of the `as` downcast | `is` proof (dataflow) | non-checked reinterpret | type confusion if the proof is unsound | **static trust** (F2) |
| D6 | walk bound | `MAX_INHERITANCE_DEPTH` (limits) | none (codegen walk removed) | class beyond 64 excluded | **Sound** ✅ (sema shared bound + inheritance check) |
| D7 | `__type_id` header present or absent | `hir_analyses::rtti_layout` (`rtti_layout.rs:35-100`) → `ClassFacts::rtti` / `HirProgram::tagless_classes` | `read::class::keeps_rtti_header` (`read/class/policy.rs:20`), used by `decl_types.rs:240`, `rtti_tag.rs:61` and the stamp `rtti_tag.rs:158-170` | tag read at offset 0 of a tagless class = field 0 read as a type id | **Sound** ✅ — a **negative** set (default: every class keeps its header), a single reader, a single source; the receivers of `is`, the trait implementers, every class with a base or a subclass, and the throwables are forced to keep it (`rtti_layout.rs:73-77,110-146`) |

Channel **D5** is the only one where an **upstream** analysis defect (the `is` proof) would turn into run-time corruption with no
safety net.

---

## Prioritised synthesis

| Prio | ID | Sev. | Subject | Action |
|---|---|---|---|---|
| 1 | F2 / D5 | S3 | `as` downcast not checked at run time, full trust in the `is` proof | lock the robustness of the `is` proof with `compile_fail` samples; optional debug check of the tag at the `as` |
| 2 | F3 / D6 | S4 | the walk bound against the inheritance limit | none (the coupling walk bound ↔ inheritance limit is sound) |

**Healthy points confirmed:** `MAX_INHERITANCE_DEPTH` shared by sema and `axle_hir` (CONV-007); `TypeId(0)` neutralised — non-user `is`/`as`
rejected in sema, post-constructor stamp gated on the same fact as the layout (CONV-025); the tag placement with a single owner
(`rtti_tag.rs`) handling the trailing throwable **and** the absence of a header on a monomorphic class; `is Trait`, the exception
catch and `is Class` all reading **stamped** closures (CONV-001); the accept set unrolled statically (no runtime table of parents)
and sorted for reproducibility.

**Verdict: the CONV-001 asymmetry is closed** (`is Class` now reads the stamped descendants). What remains open is the robustness
of the downcast (F2): the run time trusts a static proof, and the record's samples do not yet hold the reassignment case.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| A downcast (`as`) is not checked at run time; its safety is the sema `is` proof, and no `compile_fail` sample holds the reassignment case | Not finished | `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/type_ops.rs` (the proof), `tests/samples/compile_fail/` (new samples) | §898 |
