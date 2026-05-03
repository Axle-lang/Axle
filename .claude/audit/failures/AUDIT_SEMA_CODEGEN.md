# Rapport d'audit — `axle_sema` & `axle_codegen` (résiduel)

> Audit de consolidation originel élagué après landing des Waves W2/W3 partielles.
>
> **DONE since last revision** (retirés du tableau) :
>   - `IdTable::freeze` always-on (`hir_builder/tables.rs:89` — assert! release+debug)
>   - Helpers typés `IdTable::lookup_function/_type/_global/_import` (5 hits restants, dont 4 dans des doc-comments)
>   - 4 entrées sema → 1 (`sema::analyze_with_opts`)
>   - `axle_codegen::param_analysis` → supprimé, remplacé par `param_attrs.rs` (72 L, juste pour `@noalias`)
>   - `inline_trivial::substitute_params` HirNodeId dup (`renumber_in_place` exhaustif)
>   - `struct_init` sentinelle `u32::MAX` (aucune occurrence dans `expr/`)
>   - 4 peelers de pointeurs/arrays → 3 méthodes délibérées sur `HirType` (`peel_pointer`, `peel_array`, `peel_indexable`), aucun peeler ad-hoc côté codegen
>   - `lower_if` merge_bb terminé par `unreachable` — comportement délibéré, `lower_block` rentre via `current_block_is_terminated()`, pas de bloc orphelin

Ce qui reste ci-dessous est le **vrai travail structurel restant**.

---

## 1. Synthèse

| Pri | Problème |
|-----|----------|
| P0  | `LowerCtx` (578 L) — god-object à mi-chemin de découpe (Waves 2.3-2.6) |
| P0  | `panic!()` en chemin de prod sema — 79 occurrences, 29 fichiers (escape, expr/*, …) |
| P1  | `SemaProgram` (`hir_builder/program.rs`, 222 L) défini comme orchestrateur cible W2.1 mais jamais câblé dans `build_with_ctx` — code mort façade |
| P1  | Codegen reste 4-5 entrées publiques (`compile_hir_to_ir_str` / `_binary` / `_bitcode` / `_bitcode_file` + `compile_hir_to_module(_with_meta)`) — fusionnable derrière un `EmitKind` |
| P2  | `escape::promote_stack_allocations` n'examine pas les `Lambda` captures — bombe à retardement si codegen lambda atterit (cf. `axle_unfinished_audit.md` §3) |
| P2  | `bounds::check_index_access` ignore les receveurs `Dynamic` ; aucune diag pour les array dynamiques out-of-range |
| P2  | `MAX_LOOP_ITERS = 8` widen silencieusement après cap — sound mais aucune diag |
| P3  | `flow::check_function` (ownership tracker) gated par `--check-flow-ownership` (off par défaut) — la logique tourne pas en CI utilisateur |

---

## 2. Cible architecturale (résumée)

### 2.1 — Découper `LowerCtx`

Sortir `naming` (IdTable + SignatureTable, frozen après phase 1-2) en `&'p` borrowed. Sortir l'état per-fonction (scope, current_locals, current_class, current_self_param, bounds_scope) dans une struct `FnCtx` poussée/poppée comme `EmitFnCtx` côté codegen.

### 2.2 — Câbler `SemaProgram`

Migrer `build_with_ctx` vers le pipeline typé par phase déjà esquissé dans `program.rs` (`run_pre_passes` → `run_lower_pass` → `into_ctx`). Supprimer la duplication.

### 2.3 — `panic!()` → `Result`

Auditer les 79 sites. Les vrais invariants HIR doivent remonter comme `internal_err` typé. Les vrais bugs structurels restent en `panic!()` documenté.

---

## 3. Migration incrémentale suggérée

```
PR1  : SemaProgram câblé dans build_with_ctx (~1j)
PR2  : LowerCtx — sortir naming en &'p (Wave W2.3) (~2j)
PR3  : LowerCtx — FnCtx push/pop (Wave W2.4) (~2j)
PR4  : panic!() → Result, batch 1 (escape.rs + expr/access.rs + expr/calls.rs) (~1j)
PR5  : panic!() → Result, batch 2 (le reste) (~1j)
PR6  : bounds::check sur receveurs Dynamic + lambda escape walker stub (~1j)
PR7  : Codegen 4 entrées → 1 + EmitKind (~½j)
```

Total : ~7-8 jours dev étalés sur 4-5 PRs réels (groupable). Aucun item ne casse de test existant.

---

## 4. Annexe — métriques actuelles

- `axle_sema` ≈ 14 500 L, 83 fichiers
- `axle_codegen` ≈ 9 650 L, 79 fichiers
- `LowerCtx` : 578 L (`hir_builder/ctx.rs`)
- `program.rs` (SemaProgram) : 222 L
- `panic!()` en sema : 79 occurrences / 29 fichiers
- `param_attrs.rs` : 72 L (post-suppression de `param_analysis`)
