# Rapport d'audit — `axle_sema` & `axle_codegen` (résiduel)

> Audit de consolidation originel élagué après landing des Waves W2/W3 partielles. Items DONE retirés : split `error.rs` (`error/{code,diag,msg/}` landed), split `ProgramCodegen` → `ModuleCg` sub-struct (commits `1ac811b`/`a23e9ca`/`b3bf235`/PR10), `inline_trivial::renumber_in_place` exhaustive match (commit `53967f9`), bounds checking entier (cf. `axle_bounds_check_audit.md`).

Ce qui reste ci-dessous est le **vrai travail structurel restant**.

---

## 1. Synthèse

La codebase reste solide. Les problèmes restants sont :

| Pri | Problème |
|-----|----------|
| P0  | `LowerCtx` (578 L) — god-object à mi-chemin de découpe (Waves 2.3-2.6) |
| P0  | `panic!()` en chemin de prod sema — 79 occurrences, 29 fichiers (escape, expr/*, const_fold, …) |
| P0  | `IdTable::freeze` + `assert_well_formed` + `validate_references` enforced **uniquement** en `cfg(debug_assertions)` |
| P1  | `SemaProgram` (`hir_builder/program.rs`, 222 L) défini comme orchestrateur cible W2.1 mais jamais câblé dans `build_with_ctx` — code mort |
| P1  | `NamingCache` façade à demi-migrée — ~60 call-sites lisent `ctx.naming.ids.<map>.get(name).copied()` au lieu de helpers typés `IdTable::lookup_function/_type/...` |
| P1  | `axle_codegen::param_analysis` (174 L) re-scanne la HIR pour décider Direct/Alloca — sema connaît déjà mutability + addr-taken |
| P1  | 4 entrées publiques sema (`analyze`, `analyze_with_stdlib`, `analyze_stdlib_module`, `analyze_with_opts`) pour 1 concept ; même problème côté codegen (`compile_hir_to_*`) |
| P2  | `inline_trivial::substitute_params` clone le body sans ré-allouer les `HirNodeId` — IDs dupliqués si la fonction est inlinée plusieurs fois (à confirmer après le fix `53967f9`) |
| P2  | `struct_init` injecte un sentinelle `u32::MAX` quand le champ n'existe pas → si la diag est swallow, codegen GEP avec un index énorme |
| P2  | `lower_if` du codegen termine `merge_bb` par `unreachable` quand aucun edge n'y entre — empêche tout commit ultérieur sur ce BB |
| P2  | `escape::promote_stack_allocations` n'examine pas les `Lambda` captures — bombe à retardement si codegen lambda atterit |
| P2  | `bounds::check_index_access` ignore les receveurs `Dynamic` ; aucune diag pour les array dynamiques out-of-range |
| P2  | `MAX_LOOP_ITERS = 8` widen silencieusement après cap — sound mais aucune diag |
| P2  | 4 peelers de pointeurs/arrays (`peel_indexable` sema + `peel_to_array` + `peel_pointer_element` codegen + variantes) — un seul concept, à factoriser |
| P3  | `flow::check_function` gated par `--check-flow-ownership` (off par défaut) — la logique tourne pas en CI utilisateur |

---

## 2. Cible architecturale (résumée)

### 2.1 — Découper `LowerCtx`

Sortir `naming` (IdTable + SignatureTable, frozen après phase 1-2) en `&'p` borrowed. Sortir l'état per-fonction (scope, current_locals, current_class, current_self_param, bounds_scope) dans une struct `FnCtx` poussée/poppée comme `EmitFnCtx` côté codegen.

### 2.2 — Câbler `SemaProgram`

Migrer `build_with_ctx` vers le pipeline typé par phase déjà esquissé dans `program.rs` (`run_pre_passes` → `run_lower_pass` → `into_ctx`). Supprimer la duplication.

### 2.3 — Helpers typés sur `IdTable`

Ajouter `lookup_function(name) -> Option<FunctionId>`, `lookup_type(name) -> Option<TypeId>`, `lookup_global(name)`, `lookup_import(name)`. Migrer les ~60 call-sites.

### 2.4 — `panic!()` → `Result`

Auditer les 79 sites. Les vrais invariants HIR doivent remonter comme `internal_err` typé. Les vrais bugs structurels restent en `panic!()` documenté.

### 2.5 — `IdTable::freeze` always-on

Sortir le `cfg(debug_assertions)`. Les setters typés (`insert_function`, etc.) coûtent un check de booléen — négligeable en release.

### 2.6 — Peelers consolidés

Un seul `peel_to_underlying_array(ty: &HirType) -> Option<&HirType>` partagé sema/codegen via `axle_hir`.

---

## 3. Migration incrémentale suggérée

```
PR1  : helpers typés IdTable + migration ~30 call-sites les plus simples (~1j)
PR2  : SemaProgram câblé dans build_with_ctx (~1j)
PR3  : Peelers unifiés via axle_hir (~½j)
PR4  : LowerCtx — sortir naming en &'p (Wave W2.3) (~2j)
PR5  : LowerCtx — FnCtx push/pop (Wave W2.4) (~2j)
PR6  : panic!() → Result, batch 1 (escape.rs + expr/access.rs + expr/calls.rs) (~1j)
PR7  : panic!() → Result, batch 2 (le reste) (~1j)
PR8  : IdTable::freeze always-on + tests (~½j)
PR9  : bounds::check sur receveurs Dynamic + lambda escape walker stub (~1j)
PR10 : 4 entrées publiques → 1 + AnalyzeOptions (~½j)
```

Total : ~10 jours dev étalés sur 4-6 PRs réels (groupable). Aucun item ne casse de test existant.

---

## 4. Annexe — métriques actuelles

- `axle_sema` ≈ 14 500 L, 83 fichiers
- `axle_codegen` ≈ 9 650 L, 79 fichiers (+ ModuleCg PR10)
- `LowerCtx` : 578 L (`hir_builder/ctx.rs`)
- `program.rs` (SemaProgram) : 222 L
- `panic!()` en sema : 79 occurrences / 29 fichiers
- `error.rs` → split en `error/{code.rs:61, diag.rs:97, mod.rs:22, msg/...}`
