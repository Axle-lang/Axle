# 01 — The current state of annotations in Axle

> **Original inventory**: 26 June 2026 · **Re-checked against the tree on 9 August 2026.**
> The line numbers of the original version have been withdrawn: they had all drifted, and a wrong
> `file:line` costs more than it locates. The file paths, for their part, are up to date. The counts that
> go stale are replaced by the command that recomputes them.

> Last review: 2026-11-29

The core finding is unchanged: three disjoint mechanisms carry the same concept, and none shares a line
of code with the others.

---

## 1. Mechanism (A) — surface annotations, one path per name

The AST model is common, and it is the only thing that is. The parser uniformly produces an
`Annotation { name, args, span }`, attached to `Declaration.annotations` and to `StructDecl` /
`StructField.annotations`. From there, each name takes a distinct path.

**`@derive` — the right pattern.** `axle_parser/src/declarations/derive/mod.rs` keeps a table
`DERIVABLES` from name to synthesiser: adding a derivable is one line and one file. It is exactly the
target shape — but isolated in the parser, limited to `@derive`, and desugared immediately, so the
annotation does not survive.

**`@link_name` — renamed.** At the time of the inventory, `hir_builder/function/mod.rs` tested
`a.name != "link_name"` against a literal, and its validation of the "present but malformed" case lived
in an enum `LinkName` local to that module. The annotation is now `@link(symbol = …)`: a `Spec` named
`link` with `ValueShape::Fields(["symbol"])` in sema's vocabulary (`axle_sema/src/hir_builder/annotation/vocabulary.rs`, `SPECS`), read by the kernel registry (`axle_sema_kernel/src/annotation/registry.rs`),
and the CHANGELOG records the migration (`@link_name("write")` → `@link(symbol = "write")`). The field it
stamped had a second writer —
`hir_builder/pipeline/exports.rs` (`SemaPipeline::stamp_crate_symbols`) sets there the crate-mangled symbol for any function
that does not already carry one — so the field does not say where the symbol it carries comes from.

**`@fast` / `@strict`, `@upsert`, `@target`, `@packed` — one resolver each.** At the time of the
inventory, `hir_builder/function/fp_mode.rs` compared `a.name.as_str()` to `"fast"` / `"strict"` (the file
no longer exists; its successor is `hir_builder/function/declared.rs`, which reads `@float(…)` through the engine), `hir_builder/function/upsert_role.rs`
compares to a local `const UPSERT`, `hir_builder/passes/target_filter.rs` to a local `const
TARGET_ANNOTATION`, and `hir_builder/type_def/layout_decl.rs` reads `@layout(packed)` through the engine; `axle_ast::has_marker` and `axle_ast::PACKED` no longer exist. `hir_builder/function/declared.rs` gathers the first two into
one call point. That embryo is superseded: `declared.rs::resolve` now reads every annotation-decided fact
through the engine, with its schema in `hir_builder/annotation/vocabulary.rs` and its checks in `passes::annotation_check`.

**`@vectorize` / `@unroll` — an enum copied layer by layer.** `axle_common::vectorize::VectorizeHint`
crosses twenty-three files (`git grep -l VectorizeHint crates/`), parsed, carried as an AST field, copied
into a HIR field, read in codegen, plus a `loop_unroll` analysis which infers others. One attribute = one
type plus N manual copies across the layers.

**Everything else — dropped.** Unknown names are refused by the annotation check (E0011, `hir_builder/annotation/report.rs`), not carried.
A declared name is read by its resolver; the declaration's `Vec<Annotation>` is otherwise neither re-read nor
stored: it falls with the AST. No user annotation survives
lowering as an attribute.

## 2. Mechanism (B) — compiler facts, one field each

The internal facts (inline, cold, purity, termination, `fp_mode`, intrinsic…) are conceptually annotations:
a name, a fact attached to a function. Each is a dedicated field of `HirFunction` — the fifty-six public fields
of `axle_hir/src/program/model/function.rs`, about fifteen of which are analysis outputs — with its pass that
stamps it and its codegen site that reads it.

**What has changed since the campaign, and which removes part of the grievance.** The `analyses_run`
bookkeeping is no longer hand-copied: `hir_analyses/schedule.rs` is a table where each row declares its
label, its `requires`, its entry point and **the bit that its `on_ran` flips**. The order is no longer
commented prose but validated data, and the table is run by the L0 scheduler
`axle_sema_kernel::pass::Pipeline`. Adding an analysis no longer requires thinking about the flip.

What remains of the grievance, and which is the real one: **a fact is still a hard-coded field**. The table
says *when* an analysis runs; it says nothing about *what it stamps*. Two neighbouring bricks have appeared
and should be absorbed rather than doubled — `axle_hir::verdict::*` gathers facts once scattered, and
`Stamped<T>` carries `{ value, by: PassId, why: Reason }`, that is, the provenance that a fact attribute
should offer.

## 3. Mechanism (C) — field and class annotations, non-existent

`HirField` carries a name, a type, a span and a visibility — no attributes. The variant `HirTypeDef::Class`
has no annotation list either. The AST, for its part, has them: they are therefore parsed, validated by no
one, and dropped at lowering.

The consequence is structural, not cosmetic: it is impossible to write `@Column("user_id") id : i64` and
to recover `"user_id"` later, because the information has no support in the HIR. This is the widest gap
with respect to what the campaign aimed at — seeing which fields carry which annotations, building objects
by reflection.

## 4. The illegal states nothing prevents

| # | Representable state | Consequence |
|---|---|---|
| I-3 | a bit `analyses_run` read before the pass has run is `false`, indistinguishable from "analysed and negative" | correct conservatism but untyped — it is the same polarity which, on the `may_throw` side, skips an exception poll |
| I-5 | a field annotation is lost | reflection and ORM impossible |

I-1, I-2 and I-4 are closed by the resolution engine laid on 27 September 2026 (see the README of this
folder): the kernel `axle_sema_kernel::annotation` refuses a misplaced or unknown annotation with a typed
`Refusal`, and gives one place to detect a malformed or contradictory pair. Their rows are withdrawn here.

A registry closes the rest by construction: the validation of target, arguments and conflicts lives in a
single schema, a single resolver runs it, and the absence of an analysis becomes a typed `Option` rather than
an ambiguous `false`.

## 5. What each finding costs

| Finding | Cost today |
|---|---|
| one path per annotation | every new annotation must choose which one to reinvent |
| names in literals (`"link_name"`) | a typo is silent, no SSOT |
| `VectorizeHint` in twenty-three files | a hint is propagated by hand from layer to layer |
| the rest dropped | whole user features cannot be expressed |
| one fact = one hard-coded field | the addition touches the HIR, the pass, the codegen reader |
| no storage on field / class | reflection and ORM structurally impossible |
| I-3, I-5 | a fragile polarity (I-3); reflection and ORM blocked (I-5) |
