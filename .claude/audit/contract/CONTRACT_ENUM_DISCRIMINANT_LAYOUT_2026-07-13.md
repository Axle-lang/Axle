# Contract sema↔codegen — enum tag / discriminant layout + payload

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of the enum tag and its payload. Sema stamps two facts (the **backing** = width of the tag, and the
**discriminant** of each variant), plus the field types declared per variant; codegen transcribes on write
(`enum_ctor`) and on read (`match_enum`). New angle compared with the sprint-11 record TYPE_LAYOUT (which validated the
write/read symmetry): we look at the **duality tag-by-value / payload-by-index** within one stamp, the **bit-pattern of
signed/negative discriminants**, the **alignment coupling** of the union re-interpretation, and the **width policy** of
the constant-folding of explicit discriminants.

---

## Summary

The contract is **sound and single-sourced**, as the sprint-11 record had noted. The facts:

1. **Sema stamps, codegen transcribes.** `backing` (default `i32`, `resolve_backing`, `enum_.rs:164`) and `discriminant`
   (explicit or auto-incremented with `next_enum_discriminant`, `enum_.rs:85`, which saturates in `axle_common::lang`)
   live on `HirEnumVariant` (`type_def.rs:260-271`). Codegen only does `map(backing)` into an LLVM integer type
   (`types/decl_types.rs:268`) and writes/compares the `discriminant` value.
2. **The size of the union is computed once, in codegen**, via `TargetData` (`types/decl_types.rs:263-289`, `enum_body`) —
   sema never assumes a size (enum = value type, never routed to an allocation).
3. **Payload addressed by `variant_index`, tag compared by `discriminant`.** The two facts are distinct and the pair is
   locked by `test_enum_ctor_selects_layout_by_index_not_discriminant` (`enum_ctor.rs:229`, `disc=7/99`, `index=0/1`).
4. **Write and read share the same variant-layout derivation** (`variant_payload_struct`, `enum_layout.rs:44`), called
   both by `enum_ctor` (`enum_ctor.rs:84`) and by `match_enum` (`match_enum.rs:98,161`).
5. **Completeness handled upstream.** The accepted set has widened since: `HirProgram::is_supported_enum_payload` accepts
   the four owning forms that `HirType::enum_payload_drop` classifies — `string`, owned object, `Shared`/`Weak` handle,
   dynamic array — released by the `DropEnumPayload` keyed on the tag. Left out: static `T[N]`, tuples, vectors and
   enums with payloads. The gate lives in `hir_checks/types/enum_payload.rs`; duplicate / out-of-range /
   non-const discriminants are still rejected (`enum_.rs`).

No **S1/S2**. Open: **F1** (S3), a cross-check the codegen side does not make, and **F3** (S4), an alignment coupling
that is not yet written down at its reader. **F4** (S4) is a documented width policy. Verdict **APPROVED**.

---

## Coverage matrix

| Fact | Stamped (sema) | Written (codegen) | Read (codegen) | State |
|---|---|---|---|---|
| `backing` (tag width) | `enum_.rs:116` → `type_def.rs:194` | `map(backing)` `types/decl_types.rs:268` | `downcast::expect_int(unwrap_enum_tag)` `match_enum.rs:54-60` | ✅ 1 source |
| `discriminant` (tag value) | `enum_.rs:93` → `type_def.rs:269` | `const_exact(tag_ty, discriminant)` `enum_ctor.rs:77` | `const_bits(…, SignFill::Zeroed)` + `EQ` `match_enum.rs:58-63` | ✅ same tag bit pattern on both sides |
| `variant_index` (payload selector) | pattern `pattern_variant.rs:122` (`HirPattern::EnumVariant`, `pattern.rs:122`) | `variant_payload_struct(idx)` `enum_ctor.rs:84` | same, `match_enum.rs:98` and `:161` | ✅ single derivation |
| field types per variant | `HirTypeDef::Enum.variants[i].fields` | GEP+store `enum_ctor.rs:86-92` | GEP+load `match_enum.rs:70-113` (`bind_enum_payload`) | ✅ `enum_layout.rs:44-64` |
| union size/align | — (not assumed) | `abi_size/abi_alignment` `types/decl_types.rs:285-286` | same struct | ✅ TargetData, 1 computation |
| body `{iN}` vs `{iN,[KxiA]}` | declaration order | `types/decl_types.rs:263-289` (`enum_body`) | `unwrap_enum_tag` `aggregates/enum_tag.rs:15` | ✅ |

---

## Findings

### [S3] F1 — Duality `variant_index` / `discriminant`: two fields of the same stamp, not cross-checked in codegen

**Problem.** The pattern node carries **two** independent facts (`pattern.rs:122-123`): `discriminant` (compared with the
tag, `match_enum.rs:58-63`) and `variant_index` (selector of the payload layout, `match_enum.rs:98` →
`variant_payload_struct`). Codegen packs both into one `VariantSelector` (`match_pattern.rs:164-166`) without checking
that they designate **the same** variant.

**Why.** If a sema stamp diverged (the `discriminant` of variant A but the `variant_index` of variant B), codegen would
compare the tag against A and read the payload with the field struct of B → **destructuring the wrong layout** (wrong
field types, possible width mismatch on the load). The risk is low (both values are set together by the same pattern
lowering code, `pattern_variant.rs:122`), but no assertion on the codegen side ties the two. The test locks `index ≠
discriminant` (good), not their **mutual consistency**.

**Fix.** Optional: on the codegen side, derive `discriminant` from `variants[variant_index].discriminant` rather than
receiving it in parallel, so that there is a single source. Or a debug assertion linking the two. Low priority
(intra-stamp drift).

**Ref.** `crates/0-base/axle_hir/src/pattern.rs:122-123`; `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs:60,98`;
`crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_pattern.rs:164-166`.

### [S4] F3 — Union re-interpretation: alignment safety rests on `max_align`, an implicit invariant

**Problem.** `bind_enum_payload` GEPs the storage `[K x iA]` (index 1) then **re-interprets** it as the field struct of the
variant (`variant_st`, `match_enum.rs:96-105`). That is safe only because the storage is aligned to
`max_align = max(abi_alignment(variant_st))` over *all* variants (`types/decl_types.rs:274,286`) and `iA` is the integer of that
alignment (`union_storage`, `types/union_storage.rs:18-29`). So the storage alignment dominates that of any `variant_st`.

**Why.** The invariant holds today (the `max` is taken over all variants). But the relation "storage alignment ≥ alignment of
each variant" is an **implicit coupling** between two functions (`enum_body` computes `max_align`; `bind_enum_payload` does
the re-interpreting GEP assuming sufficient alignment). A change of `union_storage` (for example forcing `i8` to compact)
would break the safety of the re-interpreted load without any visible error.

**Fix.** Document the coupling ("the storage is aligned to the maximum over the variants, so any `variant_st` GEP'd onto it
is correctly aligned") at the head of `bind_enum_payload`. No code action.

**Ref.** `crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs:274,286`;
`crates/3-codegen/axle_codegen/src/hir_codegen/types/union_storage.rs:18-29`;
`crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs:70-113`.

### [S4] F4 — Constant folding of explicit discriminants in i64, backing width not applied to sub-terms

**Problem.** `eval_const_int` evaluates **the whole** discriminant expression in `i128` (`enum_.rs:205-238`),
then `enum_def` validates only the **final value** against the backing width (`limits::fits`, `enum_.rs:64`) before
narrowing it once (`i64::try_from`, `enum_.rs:93`). The intermediate sub-terms are **not** reduced to the backing width.

**Why.** This is **deliberate and documented** (`enum_.rs:211-220`): the discriminant *is* the constant engraved in the tag,
with no runtime re-evaluation, so an enum with a narrow backing whose sub-term overflows the backing but whose final value
fits is accepted. An assumed divergence from the wrap semantics of `int_eval`. Not a drift (no runtime path re-evaluates).
Noted for completeness.

**Fix.** None. Intended behaviour and commented.

**Ref.** `crates/2-sema/axle_sema/src/hir_builder/type_def/enum_.rs:205-238`.

---

## Drift channels

| Channel | State | Detail |
|---|---|---|
| Tag write vs read | **Sound** | writer `const_exact(tag_ty, discriminant)` (`enum_ctor.rs:77`), reader `const_bits(…, SignFill::Zeroed)` (`match_enum.rs:60`): both yield the same tag bit pattern, signed discriminants included |
| Payload layout write vs read | **Sound** | `variant_payload_struct(variant_index)` single, called on both sides (`enum_ctor.rs:84` / `match_enum.rs:98`); test `enum_ctor.rs:229` |
| Union size (does sema assume it?) | **Sound** | computed once in codegen via `TargetData` (`types/decl_types.rs:263-289`); sema assumes nothing (enum = value) |
| `variant_index` ↔ `discriminant` consistency | **Not cross-checked** (F1) | two fields of the same stamp consumed separately; intra-stamp drift not detected on the codegen side |
| Storage ↔ variant alignment | **Implicit coupling** (F3) | safe because `max_align` dominates; the relation between `enum_body` and `bind_enum_payload` is not documented |
| Unsupported payloads | **Rejected upstream** | `HirProgram::is_supported_enum_payload` (`axle_hir/src/program/model/value_type.rs:198`) admits the owning forms; `hir_checks/types/enum_payload.rs` rejects a static `T[N]`, tuple, vector or payload-bearing enum before codegen |

---

## Prioritised synthesis

| Prio | ID | Sev. | Subject | Action |
|---|---|---|---|---|
| 1 | F1 | S3 | `variant_index`/`discriminant` not cross-checked in codegen | derive the discriminant from `variants[index]`, or a debug assertion |
| 2 | F3 | S4 | safety of the re-interpreted load coupled to `max_align` (implicit) | document the coupling at the head of `bind_enum_payload` |
| 3 | F4 | S4 | i128 fold, backing width not applied to sub-terms | none (deliberate, documented) |

**Healthy points not to regress:** a single source of union size (codegen / TargetData); the variant-layout derivation shared
by write and read; tag compared by value / payload addressed by index locked by a test; unsupported payloads and invalid
discriminants rejected in sema before codegen.

**Verdict: APPROVED** (single-sourced contract, no re-derivation; 2 open items, neither a functional defect: the F1 cross-check and the F3 coupling to document).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `variant_index` and `discriminant` are not cross-checked in codegen (intra-stamp drift); the union alignment coupling is undocumented | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs` | §897 |
