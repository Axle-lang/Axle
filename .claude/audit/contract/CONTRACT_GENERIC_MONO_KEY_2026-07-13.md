# Contract sema↔codegen — Generic monomorphisation key

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of the monomorphisation key. How a generic instance (`ArrayList<File>`, a generic free function) is
**identified** and **deduplicated**, which field carries the instantiation, and how sema↔codegen consistency is
guaranteed (same key ⇒ same `TypeId` ⇒ same LLVM named struct). Angle: is the uniqueness of the instance
**structurally guaranteed** or does it rest on a cache discipline? What happens if an unsubstituted `TypeParam`
**leaks** into codegen?

---

## Summary

Monomorphisation lives **entirely in sema** (`hir_builder/stdlib_class/` + the `instantiate/` subfolder); codegen
**reads** what sema has materialised (named struct indexed by `TypeId.0`, method symbols already mangled) and
**never** re-derives the key from the type arguments. Pass 3 consults the stamped flag through
`units::emits_a_body` (`units.rs:244`), not through the type arguments.

Key mechanics:

- **Key = `(template_id, InstantiationKey::of(args))`** where `InstantiationKey::of` is `format!("{args:?}")` (the
  structural `Debug` of the `Vec<HirType>`), `ctx/generics.rs:52-53`. Cache: `GenericsCtx::instances:
  HashMap<(TypeId, InstantiationKey), TypeId>` (`ctx/generics.rs:49`), hit `build.rs:130` (`cached_instance`), insert
  `build.rs:180` (`remember_instance`). Twin cache for free functions: `GenericsCtx::free_fns` (`ctx/generics.rs:55`),
  hit `free_fn.rs:123`, insert `free_fn.rs:178`.
- **The key rests on the concrete arguments (type identity), not on the FFI dimensions.** This is the central
  correctness point: `ArrayList<File>` ≠ `ArrayList<Socket>` although both share the FFI dimension `i64`
  (`instantiate/mod.rs:24-28`, `build.rs:123-130`), locked by `test_instantiation_key_distinct_class_args_differ` /
  `test_instantiation_key_identical_args_match` (`instantiate/tests.rs:12-30`).
- **Two names**: a readable `ArrayList<File>` for diagnostics/HIR, and an FFI symbol mangled as
  `__axle_stdlib_{stem}_{Class}_{T…}_{method}` via `mangle_generic_method`
  (`axle_common/src/abi/stdlib_symbol.rs:109-131`), applied to the method clone (`method_clone.rs:95,112`).
- **Sema↔codegen consistency**: same key → same `instance_id` (cache); same `TypeId.0` → a single named struct
  (`codegen types/decl_types.rs:25-57`, `types/table.rs:347-350`). Template bodies are **not** emitted
  (`is_template_body`, stamped by `template_body.rs:77` through `analysis_doors.rs:113`, read by `units.rs:244`).

No **active S1/S2**. But the uniqueness and the absence of collision rest on **two properties that the types do not
guarantee**: the **injectivity of the derived `Debug` of `HirType`** (S3) and the **absence of a write-once guard on the
HIR type table** (`push_type` append-only, S3) — plus a **silent `i8` placeholder** for a leaked `TypeParam` which,
unlike `Error`, raises no error (S2-latent).

---

## Coverage matrix

| Step | Site | Fact / key | State |
|---|---|---|---|
| Template lookup | `instantiate/mod.rs:120` (`try_instantiate`) | `template_id` | ✅ |
| Arity check | `instantiate/mod.rs:285-288` | args.len == type_params.len | ✅ before substitution |
| Key construction | `ctx/generics.rs:52-53` | `(template_id, format!("{args:?}"))` | ⚠️ Debug (F1) |
| Dedup (hit) | `build.rs:130` | returns the `existing` TypeId | ✅ |
| Substitution of fields / TypeParam | `subst.rs:121-139` | `TypeParam(i) → args[i]` | ✅ out of bounds → `Error` (`:130-139`) |
| Substitution of method bodies | `body_subst.rs:48-58` | + `User(template)→User(instance)` | ✅ |
| Method clones | `method_clone.rs:60` (`clone_method_for_instance`) | `fid_map` template→instance | ✅ no shifting `filter_map` |
| Dispatch table rebuild | `table_rebuild.rs:51-75` | short keys remapped through `fid_map` | ✅ dispatch on clones |
| Instance push | `mint.rs:124,135` (`push_type`) | id = `types.len()` | ⚠️ no freeze (F3) |
| Cache insert | `build.rs:180` | `remember_instance` | ✅ |
| Symbol mangling | `axle_common/src/abi/stdlib_symbol.rs:109-131`, `method_clone.rs:95,112` | `__axle_stdlib_…_{T}_…` | ✅ in `axle_common` (SSOT) |
| Template body skip | `units.rs:244` (`emits_a_body`) | `is_template_body` | ✅ CONV-001 |
| TypeId→struct map | `codegen types/decl_types.rs:25-57` | `register_user_type(id.0)` | ✅ 1:1 |
| Residual TypeParam | `codegen types/table.rs:214` | → `i8` **silent** | ⚠️ (F2) |

---

## Findings

> **Re-verified on 14 September 2026.** F3 changes meaning: the type table is indeed a bare `push` with no `freeze`, but
> imitating a freeze on it now goes **against** a documented decision — CONV-027 sets the id-indexed vectors as
> append-only by construction ("`push_*` mints the id from the table length and an append moves no id already handed
> out"), and `check_program_tables_pushed_through_one_door.sh` holds the single-door half. What survives is the
> observation, not the recommendation.


### [S3] F1 — Instance uniqueness rests on the injectivity of the `Debug` derived from `HirType`, not on an `Eq`/`Hash`

**Problem.** The dedup key is `format!("{args:?}")` — the `Debug` serialisation of the `Vec<HirType>` (`ctx/generics.rs:52-53`).
`HirType` is deliberately **not** `Eq`/`Hash` (float payloads, `ctx/generics.rs:12`), hence the use of the `Debug` rendering as
the canonical key. The correctness of the dedup therefore depends entirely on **two properties of the `Debug`**:
- **injectivity** — two distinct `Vec<HirType>` must never render the same string, otherwise a **collision**: one `TypeId`
  for two distinct instances → a shared `type_args` → miscompile (the "frozen-return hole" that the design closes,
  `mod.rs:22-28`);
- **determinism / canonicity** — identical arguments must render the same string, otherwise a **double instantiation**:
  two `TypeId`s for the same instance → two `push_type`, two named structs.

**Why.** This is a correctness contract carried by a derived textual representation, **not** by the type system. Adding a
field to `HirType` (or to a nested type) whose `Debug` would not print a semantic distinction (for example two variants
rendering `"User(TypeId(3))"` while differing on a non-Debug field) would reopen the collision channel **silently**. The
only defence today is the test set `instantiate/tests.rs:12-30`, not a structural guarantee.

**Fix.** In the long run, give `HirType` an explicit **canonical** mono key (an injective projection that is checked, for
example a structural `Eq`+`Hash` encoding reserved for keying, distinct from the type carrying the payloads). Failing that,
widen the test coverage to nested types (`ArrayList<ArrayList<File>>`, nullable, arrays) to anchor the injectivity.

**Ref.** `crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs:12,49,52-53`;
`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/build.rs:130,180`.

### [S2] F2 (latent) — An unsubstituted `TypeParam` reaching codegen becomes a silent `i8`, without an error

**Problem.** `HirTypeMapper::map` maps `TypeParam(_) → i8` (`types/table.rs:214`) — a zero-sized placeholder that "emits without
crashing". The comment (`types/table.rs:211-213`) specifies that this is supposed to happen only for a **template body** (never
called, never allocated). Unlike the `Error` arm, which raises an `internal_err` (`types/table.rs:217`), `TypeParam` raises
**nothing**.

**Why.** If a template/instance drift let an unsubstituted `TypeParam` leak into a **real instance** (stale arguments,
incomplete substitution on a nested path, an uncollapsed `match type`), its data would be silently represented as an `i8`
of size 1 → **layout/ABI corruption without any diagnostic** (a pointer or scalar field reduced to one byte). The
placeholder is a convenience for emitting template bodies, not a guard; it masks precisely the symptom that should fail
loudly.

**Fix.** Distinguish the two contexts: in an emitted body (not `is_template_body`), a residual `TypeParam` must raise an
`internal_err` (as `Error` does), not fall back to `i8`. Codegen knows whether it is emitting a template body
(`units::emits_a_body`, `units.rs:244`) — the same predicate can gate the severity of the `TypeParam`
mapping. This turns a latent miscompile into a typed failure.

**Ref.** `crates/3-codegen/axle_codegen/src/hir_codegen/types/table.rs:211-217`;
`crates/3-codegen/axle_codegen/src/units.rs:244`;
`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/subst.rs:124-139`.

### [S3] F3 — The HIR type table (`push_type`) is append-only, with no write-once guard (CONV-027)

**Problem.** `HirProgram::push_type` (`crates/0-base/axle_hir/src/program/doors.rs:50-54`) is a plain `Vec.push`: `id = types.len()`, no `freeze` guard.
Generic instances are pushed **in the middle of lowering** (`instantiate/mint.rs:124` for a struct, `:135` for a class,
under `mint::instance`, `mint.rs:109`) and then patched through `types_def_mut` (`build.rs:337`). The uniqueness of instances comes
from **no structural freeze** — only from the discipline of the `generics.rs` cache + the injectivity of
`InstantiationKey` (F1).

**Why.** CONV-027 protects index-addressed tables from a late push that would shift already-observed ids. Here the
write-once freeze **does exist**, but on the **codegen** side, on the LLVM function table (`program_codegen.rs:194`,
`self.mcg.freeze()`, and the `assert!` on `declare_function`), **not** on the HIR type table where the instances live. The real risk is low
(codegen runs after sema has finished populating `types`, so the `TypeId.0` are stable when codegen indexes them), but the
write-once contract is not materialised on this table — a late sema pass that pushed a type after a pass had already
captured `TypeId`s would produce an undetected shift.

**Fix.** The recommendation is superseded: CONV-027 documents the append-only door (`push_*` on the `HirProgram` vectors) as
the contract, so no freeze is wanted on this table; the residual point is only that the door is single.

**Ref.** `crates/0-base/axle_hir/src/program/doors.rs:50-54`;
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/program_codegen.rs:194`.

---

## Drift channels

| # | Stamped fact (sema) | Read by codegen | Risk if divergent | Guard |
|---|---|---|---|---|
| D1 | `instance_id` unique per `(template, Debug(args))` (`build.rs:130,180`) | `codegen types/decl_types.rs:25-57` maps `TypeId.0`→struct 1:1 | collision (1 TypeId / 2 instances) or double instantiation (2 TypeIds / 1 instance) | `Debug` injectivity + tests `instantiate/tests.rs:12-30` — **no type-level guarantee** (F1) |
| D2 | complete substitution of `TypeParam` (`subst.rs`) | `types/table.rs:214` `TypeParam→i8` **silent** | silent layout/ABI corruption | `is_template_body` skips template bodies (`units.rs:244`); but the silent mapping on a leak (F2) |
| D3 | mangled symbol `__axle_stdlib_…_{T}_…` (`method_clone.rs:95,112`) | emitted as is | link to the wrong monomorph | SSOT mangling `axle_common::abi::stdlib_symbol` ✅; `.axle`↔native sync guarded by `build.rs` |
| D4 | `is_template_body` (`template_body.rs:77`) | `units.rs:244` `emits_a_body` skip | emission of a body with an unresolved `TypeParam` | flag stamped and read (CONV-001) ✅ — see F2 for the uncovered case |
| D5 | `type_args` of the instance (identity, not FFI dims) | read for the layout | `File`/`Socket` would collide if the key were the dims | key = concrete args, not `mono_dims` (`build.rs:123-130`) ✅ |

Channel **D1** is the most structurally fragile (correctness carried by a `Debug` string, not by an `Eq`); **D2** is the
most dangerous in case of a leak (a silent `i8` = a miscompile without diagnostic).

---

## Prioritised synthesis

| Prio | ID | Sev. | Subject | Action |
|---|---|---|---|---|
| 1 | F2 / D2 | S2 (latent) | a leaked `TypeParam` becomes a silent `i8` (versus `Error`, which raises) | raise `internal_err` for a residual `TypeParam` outside a template body |
| 2 | F1 / D1 | S3 | instance uniqueness = injectivity of the `Debug` of `HirType`, untyped | an explicit canonical mono key; widen the tests to nested types |
| 3 | F3 | S3 | HIR type table without a write-once guard (CONV-027) | none: CONV-027 is the decision (append-only door, single) |

**Healthy points confirmed:** codegen reads `TypeId.0`→struct without re-deriving the key (CONV-001); template bodies not
emitted (`is_template_body`); key on concrete arguments, not FFI dimensions (closes the frozen-return hole); mangling as SSOT
in `axle_common`; method clone in a strict loop preserving the order of the `MethodId`s; dispatch table rebuilt on the
substituted clones.

**Verdict: NEEDS WORK** — no active bug, but the silent `i8` placeholder (F2) turns a possible substitution drift into a
silent miscompile: hardening it into an `internal_err` is a clear and cheap gain in robustness.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Instance uniqueness rests on the `Debug` rendering of `HirType` (no `Eq`/`Hash` key); `InstantiationKey` is a `Debug` string | Not started | `crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs` (`InstantiationKey::of`) | §398 |
| An unsubstituted `TypeParam` reaching codegen maps silently to `i8` (no diagnostic) | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/types/table.rs` (the `TypeParam` arm) | §15.8 |
