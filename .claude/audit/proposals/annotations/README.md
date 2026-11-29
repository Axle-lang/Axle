# Rework of `sema` / `codegen` — unified annotation engine (`axle_attr`)

> **Design**: 26 June 2026 · **Status checked on 9 August 2026: nothing is built.**
> No `axle_attr` crate, no `AttrRegistry` nor `AttrSet`; `@link_name` has been replaced by
> `@link(symbol = …)`, a `Spec` of the kernel registry (`axle_sema_kernel/src/annotation/registry.rs`,
> see CHANGELOG `link_name` migration); `VectorizeHint` still crosses twenty-three files; and
> neither `HirField` nor `HirTypeDef::Class` carries an attribute list. The campaign is not registered
> on the live ledger `.claude/roadmap/README.md` either: it was never taken up.
>
> **First foundation laid on 27 September 2026.** The resolution engine exists, in a form other than
> `axle_attr`: `axle_sema_kernel::annotation` (L0 — a `Registry` of `Spec`s, and `resolve` which returns in
> one pass the values and the typed refusals) and, on the policy side, `axle_sema::hir_builder::annotation`
> (the table of the seven annotations, the `Site`s, the check `passes::annotation_check`, the reading
> `annotation::read`). It closes I-1, I-2 and I-4 of report 01. Nothing is yet carried onto the HIR
> (`AttrSet`), `@vectorize` / `@unroll` remain outside the engine, and `@target` / `@upsert` / `@derive`
> are in the `Free` form there. See `.claude/docs/overview/kernels/annotations.md`.
>
> **Original mandate**: consolidation, no language feature, semantically identical.
>
> Last review: 2026-11-29

---

## The thesis, unchanged

Three disjoint mechanisms carry one and the same concept — *a named fact attached to a declaration*:

- **(A) surface annotations**: `@derive` desugared at parse time from a table (the right pattern),
  `@link(symbol = …)` read through the kernel annotation engine (`@link_name` is refused as an unknown
  name, with `link` suggested), `@vectorize`/`@unroll` carried by an enum copied layer by layer, and any
  other name refused with E0011.
- **(B) compiler facts**: about forty fields on `HirFunction`, stamped by as many analysis passes, each
  wired by hand from end to end.
- **(C) field / class annotations**: non-existent — nothing stores them, so no ORM and no reflection is
  expressible.

None of these columns shares a line of code with the others: neither a common type "resolved annotation"
nor a registry that knows where a name applies, which arguments it accepts, and who handles it. Without
this foundation, each annotation invented its own path.

This thesis still holds. What has changed is the ground on which it would apply.

## What the tree has acquired since, and which changes the plan

Four mechanisms have arrived in the meantime. None is the annotation engine, but each occupies a part of
it — the plan must connect to them instead of duplicating them.

- **Scheduling has become data.** The analyses have their table (`hir_analyses/schedule.rs`): each row
  declares its label, its `requires`, its entry point, and the `analyses_run` bit that its `on_ran` flips.
  The hand-copied bookkeeping that report 05 §4 targeted no longer exists — it was closed by this route,
  not by the attribute registry. The same holds for the blocking checks
  (`hir_builder/pipeline/checks_schedule.rs`), run by the L0 scheduler `axle_sema_kernel::pass::Pipeline`.
  **The attribute registry must not propose a scheduler again**: one exists, generic and tested.
- **The facts are being grouped.** `axle_hir::verdict::{abandoned, abi, arith, class, confinement, ctor,
  div, escape, last_drop, monitor, range, rethrow, return_claim, sharing, trait_release, writes}` gathers
  facts that used to be scattered fields. It is a step towards "a bag of
  facts per node" without being one — the plan must say whether it absorbs these modules or relies on them.
- **Provenance exists.** `axle_hir::Stamped<T>` (`axle_hir/src/stamp/mod.rs`) carries `{ value, by: PassId,
  why: Reason }` — precisely the "who decided that, and why" that an `AttrSet` of compiler facts should
  offer. To reuse, not to reinvent.
- **Codegen has a single door onto the HIR.** `hir_codegen/read/`, guarded by the `axle_internal_lint`
  rule `hir-read-outside-reading-surface`, is the only place from which codegen reads the HIR. The
  `codegen::attr_emit` foreseen by report 02 is a natural occupant of this door, not a second one.

## The reports

| # | File | Subject | Status |
|---|---|---|---|
| 01 | [`01-etat-actuel.md`](01-etat-actuel.md) | the inventory of the three mechanisms | re-checked on 2026-08-09 |
| 04 | [`04-reflexion.md`](04-reflexion.md) | compile-time reflection and the opt-in runtime table | design, not built |
| 05 | [`05-doublons.md`](05-doublons.md) | the duplicates to eliminate | re-checked; §4 withdrawn (closed another way) |

Reading order: **this page → 01 → 04 → 05**.

## The invariants, if the rework is resumed

1. **Semantically identical.** No `compile_pass` / `compile_fail` changes colour, no `E0xxx` code moves,
   `crates/2-sema/axle_sema/tests/invariants.rs` stays green (CONV-034).
2. **The founding contract is reinforced, not bypassed.** Every recognition, validation and decision lives
   in sema; codegen reads the resolved `AttrSet` through `read/`.
3. **Layer boundaries.** `axle_attr` would be a pure L1 (data, `#![forbid(unsafe_code)]`), the registry and
   the handlers L2, the emission L3. No upward dependency (`check_layers.sh`).
4. **Zero cost by default.** No runtime table, no metadata byte, until a real dynamic-reflection site
   exists — and a watchdog to guarantee it, with its two fixtures, otherwise the gate does not count.
5. **Additive migration.** Each step leaves the tree compilable and the watchdogs green; the compiler facts
   migrate one at a time, last.
6. **A name unknown to the registry is refused, never dropped.** It earns E0011 (`hir_builder::annotation::report`),
   and the refused annotation states nothing.

## The question that comes before the resumption

The user surface (reflection `std::reflect`, `@Entity`, ORM) is **designed** in report 04 but explicitly
outside the consolidation mandate. Resuming the sprint without first settling this question amounts to
building an engine for a single passenger: the four existing annotations work today, badly but they work.
What justifies the engine is what it **unlocks** — and that is a language decision, not a consolidation one.
