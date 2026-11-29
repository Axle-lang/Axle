# 05 — Catalogue of duplicates → helpers, state classes, constants

> Last review: 2026-11-29

> **Original catalogue**: 26 June 2026 · **Re-checked on 9 August 2026.**
> Purpose: list the duplicated patterns that the engine would eliminate, and name the helper, the class
> or the constant that replaces them. The original line numbers have been withdrawn — they have all drifted
> since, and a wrong `file:line` locates less well than a bare path.
>
> **One duplicate has been withdrawn from this catalogue**: the `AnalysesRun` bookkeeping, closed since by
> another route (see the note at the end of §3).
>
> **Status of the design (see the README of this folder).** The `axle_attr` helpers sketched in this
> catalogue (`AttrRegistry`, `AttrSet`, `AttrResolver`, `attr_names.rs`, `attr_errors.rs`) were **not built**:
> the resolution engine laid on 27 September 2026 is `axle_sema_kernel::annotation`. Their code sketches have
> been withdrawn. What remains open is the duplicate itself, listed in the "Limits / Uncabled" table at the end.

---

## Table of contents

1. Duplicates of **annotation recognition** → table + helpers
2. Duplicates of **field access** (compiler facts) → `AttrSet::has/get`
3. Duplicates of **hint propagation** (`VectorizeHint`) → a single `AttrSet`
4. **State-bearing classes** to introduce
5. **Constants & errors** to centralise (`attr_names.rs`, `attr_errors.rs`)
6. New **watchdogs** guaranteeing non-regression

---

## 1. Duplicates of annotation recognition → table + helpers

### Finding

Three distinct ways of "recognising an annotation name" coexist:

| Site | Form | Source |
|---|---|---|
| `@derive` | table `DERIVABLES` + dispatch | `axle_parser/.../derive/mod.rs` |
| `@link_name` | `if a.name != "link_name"` (string match) — since renamed `@link(symbol = …)` | `axle_sema/.../function/mod.rs` at the time of the inventory |
| `@vectorize`/`@unroll` | match on tokens in the loop-slot parser | `axle_parser/.../statements/loops.rs` at the time of the inventory (now `statements/mod.rs:180-181`) |

### Replacement (not built)

A single table `BUILTIN_ATTRS` (generalisation of `DERIVABLES`) and a resolution helper, `AttrRegistry::resolve_name`.
The kernel engine has taken this place: its `Registry` of `Spec`s is the single table, and `suggest` answers
for a misspelt name (`registry.rs:82`).

**Gain** (the rationale still holds): three recognition grammars → one; the name stops being a local literal
and becomes an entry of a table.

---

## 2. Duplicates of field access → `AttrSet::has/get`

### Finding

Each compiler fact is read through a dedicated field, scattering the same `if f.<flag>` / `match f.<enum>`
pattern through codegen:

| Read | Example site |
|---|---|
| `read::function::inline_hint(f)`, matched against `InlineHint::Always` | `axle_codegen/.../optimization/attrs/inline_hint.rs` |
| `f.link_symbol` (Option, read in several places) | `axle_sema/.../hir_builder/pipeline/exports.rs` (`stamp_crate_symbols`), codegen declares |
| `step.vectorize_hint` (Option read in the codegen loop) | `axle_codegen/.../loops/range/latch.rs` |

### Replacement (not built)

Two helpers, one access pattern: `AttrSet::has(id)` in place of every `if f.<bool_flag>`, `AttrSet::get(id)`
in place of every `f.<opt_field>` plus reading the arguments, and `require(id)` returning a typed error.
The `HirFunction` stamp fields (report 01 §2) would become entries of a single `attrs: AttrSet`, and the access
pattern would be uniform and tested once.

> Migration note (report 06): the fields are **not** removed in one go. One adds `attrs`, switches one reader,
> checks equality, then removes the field. The target helper is `has/get`. This migration method still applies
> to the fields that remain (see the Limits table).

---

## 3. Duplicates of hint propagation (`VectorizeHint`) → a single AttrSet

### Finding (measured)

`VectorizeHint` is copied by hand across twenty-three files (`git grep -l VectorizeHint -- crates`): AST → HIR →
codegen, each layer redeclaring the transport. It is the most visible duplicate — a single hint concept that
touches the whole height of the pipeline.

### Replacement (not built)

The hint would **no longer be a type carried from layer to layer**: it would be an `Attr` in the `AttrSet` of
the loop. The conversion into `VectorizeHint` (internal) would survive only at the codegen boundary, through a
single helper, `Attr::to_vectorize_hint`. The gain would be twenty-three files touching `VectorizeHint` → two (the
handler and the reader). This is **open**, see the Limits table.

---

> **Withdrawn from this catalogue — the `AnalysesRun` bookkeeping.** The campaign counted this duplicate among
> the largest: one bit, its flip, its assert and its readers to be synchronised by hand for each analysis. It
> has since been closed by another route than the attribute registry: `hir_analyses/schedule.rs` is a table
> where each row declares its `requires` and the bit that its `on_ran` flips, run by the L0 scheduler
> `axle_sema_kernel::pass::Pipeline`. The "must run after X" order is no longer commented prose, it is validated
> data. **The annotation engine must therefore not propose a scheduler again** — it plugs into the existing one.

---

## 4. State-bearing classes to introduce

The original brief asked explicitly for "some notions deserve a class (state in `self`, chained calls)". The
design proposed two classes carrying the engine's state: an `AttrResolver` holding the registry, the error list
and the lowering context, so that resolution would be a chained call instead of a manual threading of
`(&mut program, &mut errors, &registry)` at each call; and an `AttrRegistry` built by chaining the built-in table
with extra specs. Both are **dropped**: the kernel engine exposes `resolve` as a function over its registry, and
the threading argument is answered there. The rationale is kept because it names the pattern the L0 kernel
already applies to `Pipeline` and `FnBuilder`.

| State threaded by hand today | Would live in `self` |
|---|---|
| `&registry` passed to each recognition | `AttrResolver.registry` |
| `&mut errors` passed to each diagnostic | `AttrResolver.errors` |
| `&mut ctx` (interning, ids) | `AttrResolver.ctx` |

---

## 5. Constants & errors to centralise

### 5.1 `attr_names.rs` — the SSOT of names (removes literals)

The design put every annotation name in one module, `attr_names.rs`, the only place where a name is a string
(`INLINE`, `COLD`, `LINK_NAME`, `VECTORIZE`, `UNROLL`, `DERIVE`). **Partly obtained by another route**: the
`"link_name"` literal of `function/mod.rs` no longer exists (the annotation is `@link`, a `Spec` of the kernel
registry, `axle_sema_kernel/src/annotation/registry.rs`). **Still open**: the parser literals `"vectorize"` and
`"unroll"` in `axle_parser/src/statements/mod.rs:180-181`. See the Limits table.

### 5.2 `attr_errors.rs` — error factories (model of the existing `SemanticError::*`)

The design gave each annotation error a factory: illegal target (I-1), missing argument, too many arguments,
bad argument type (which would subsume `malformed_link_name`), and an unknown name ignored with a warning
(formalising the silent drop). **Dropped with the design**, the kernel `Refusal` values play this role. The
requirement is kept: for a malformed `@link`, the **same `E0xxx` code** as before must be kept (mapping explicit
in the handler), so that `compile_fail` stays identical.

### 5.3 Summary of the centralised constants

| Category | Before | After |
|---|---|---|
| Annotation names | literals scattered | the kernel registry for `@link`, parser literals for `vectorize` / `unroll` (open) |
| Target masks | implicit per site | the kernel `Site` values (`Site::Function`, …) |
| Error messages | `extract_link_name` + `malformed_link_name` | the kernel `Refusal` values; the `@link` diagnostics are the annotation factories of `error/msg/annotation.rs` (`repeated_annotation_field`, E0001) |
| LLVM attributes | centralised in `axle_codegen_kernel::attributes` (`AttrKind`) | **unchanged** (sound) |

---

## 6. New watchdogs guaranteeing non-regression

On the model of the existing `tools/watchdogs/check_*.sh` (one invariant, one script):

| Gate | Invariant guaranteed |
|---|---|
| annotation-name literal | no annotation-name literal outside the registry. **A lint pass**, not a script: CONVENTIONS §11 decides that a property of the *code* is an `axle_internal_lint` rule — model `inline-symbol-literal` |
| `check_no_reflect_table_without_use.sh` | no runtime table emitted without a dynamic-reflection site (report 04) |
| `check_no_field_attr_drop.sh` | every field-lowering site calls `resolve(field.annotations, Field)` (closes the gap C) |

The two gates on handlers and on single writers of `AttrSet` are withdrawn with the design they guarded.

---

## 7. Numerical summary of the eliminations (targets)

```
  Grammaires de reconnaissance d'annotation   3  → 1   (table BUILTIN_ATTRS)
  Champs-stamps lus par champ dédié (codegen) ~15 → 1 motif (AttrSet::has/get)
  Fichiers touchant VectorizeHint             17  → 2   (handler + lecteur)
  Littéraux de nom d'annotation               ≥6  → 0   (attr_names.rs)
  Validations ad hoc par annotation           N   → 1   (check_target/arity/arg_types réutilisés)
  États illégaux I-1…I-5 (rapport 01 §4)       5  → 0   (fermés par AttrSchema)
```

These figures are targets written at the time of the design; the status column is the one to read.

