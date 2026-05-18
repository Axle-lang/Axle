# ARCHITECTURE_AUDIT — Axle compiler

> **Périmètre** : architecture macro du workspace (15 crates, ~90 k LOC Rust). Couvre : layering inter-crate, single-responsibility, fichiers gros, naming, ABI/constants discipline, builders, dead code, contrat "codegen lit, sema décide".

---

## 1. Statut global

**Verdict** : `MAINTENANCE`. Tous les chantiers structurants identifiés à l'audit initial sont landés. Restent 2 items de polish (E-04 naming, B-03/B-05 god-structs) — refactor profond planifié dans la roadmap, non bloquant.

L'archi **macro** reste saine :
- `tools/check_layers.sh` clean.
- `axle_codegen::labels::*` rigoureusement utilisé.
- `axle_common::abi::*` source unique de vérité ABI.
- Tous les `MemoryEffect` variants projetés sur `readnone`/`readonly`/`writeonly` LLVM attrs.
- Tous les fichiers de prod ≤ 450 LOC hors tests (sauf allowlist organique courte).

---

## 2. Items fermés (référence)

### 2.1 Splits de fichiers > 400 LOC (catégorie C) — 20 fichiers

| Fichier original | LOC | Résultat |
|---|---:|---|
| `axle_hir/src/program.rs` | 939 | `program/{mod, function, parameter, analysis_fields}.rs` |
| `axle_hir/src/visitor.rs` | 926 | `visitor/{mod, walk, walk_mut}.rs` |
| `axle_hir/src/expr.rs` | 690 | `expr/{mod, …}.rs` |
| `axle_hir/src/stdlib_metadata.rs` | 621 | `stdlib_metadata/{mod, types, defaults}.rs` (max 277) |
| `axle_hir/src/ty.rs` | 611 | `ty/{mod, classify, peel}.rs` (max 296) |
| `axle_hir/src/program/mod.rs` (post-split) | 484 | `program/{mod, queries, invariants}.rs` (max 315) |
| `escape/arena.rs` | 682 | `escape/arena/{mod, collector, promoter, tests}.rs` |
| `axle_cli/src/main.rs` | 669 | `axle_cli/commands/*` |
| `axle_cli/src/pipeline.rs` | 488 | `pipeline/{mod, emit}.rs` (max 328) |
| `axle_doc/src/render.rs` | 651 | `render/{mod, decl, doc_block, util}.rs` (max 191) |
| `axle_doc/src/extract.rs` | 567 | `extract/{mod, tokens, walker}.rs` |
| `axle_sema/.../pretty/hir_dump.rs` | 990 | `pretty/hir_dump/{mod, stmt, expr}.rs` (max 411) |
| `axle_sema/.../type_def.rs` | 537 | `hir_builder/types/{mod, …}.rs` |
| `axle_sema/.../uninit_alloc.rs` | 515 | `uninit_alloc/{mod, …}.rs` |
| `axle_sema/.../monotonic_break.rs` | 499 | `monotonic_break/{mod, …}.rs` |
| `axle_sema/.../stdlib_class.rs` | 490 | `stdlib_class/{mod, …}.rs` |
| `axle_sema/.../ownership/flow/walk.rs` | 441 | `flow/{mod, walk, state, tracker, diagnostics}.rs` |
| `axle_sema/.../transforms/slot_class.rs` | 420 | `slot_class/{mod, …}.rs` |
| `axle_sema/.../transforms/inline_trivial.rs` | 379 | `inline_trivial/{mod, …}.rs` |
| `axle_codegen/.../ops/mod.rs` | 430 | `ops/{mod, arith, cmp}.rs` (max 229) |

### 2.2 Reclassements de sous-dossiers (catégorie D)

- `hir_codegen/optimization/` (13 fichiers plats) → `optimization/{metadata, attrs, intrinsics}/` ✅
- `hir_builder/util/` (mono-fichier) → contient maintenant `root_binding.rs` ✅

### 2.3 Builders / helpers (catégorie G)

- **G-01 `MergeAlloca`** : N/A — codegen utilise des `phi` partout.
- **G-02 `Diamond`** : ✅ `expr/diamond.rs` expose `pub(in crate::hir_codegen)` les helpers réutilisables.
- **G-03 `LoopFrame`** : ✅ `HirLoopBuilder` (`loops/mod.rs`) avec dispatch via `LoopShape`.
- **G-04 `ClassLowerCtx`** : N/A — `alloc/heap.rs::build_alloc()` dispatch via `AllocKind`.

### 2.4 Constantes / ABI / labels (catégorie F)

- **F-01** `internal_err(format!(...))` multi-line aux sites de diag — 0 hits.
- **F-03** `MAX_INHERITANCE_DEPTH` centralisé dans `axle_common::limits`.
- **F-04 REJETÉ** : `axle_runtime` ne doit pas dépendre de `axle_common`.

### 2.5 Codegen lit, sema décide (catégorie I)

- **I-01** : 0 violation in-tree.
- **I-02 (musttail)** : codegen lit `cg.hir.tail_call_sites`.
- **I-02 (purity → memory)** : ✅ `apply_purity_attrs` exhaustif sur `MemoryEffect` → `readnone`/`readonly`/`writeonly`.
- **I-03 (range_md Char)** : ✅ centralisé via `attach_for_hir_load` + const `CHAR_RANGE_HI_EXCLUSIVE`.

### 2.6 Dead code / surface API (catégorie H)

- **H-01** pub→pub(crate) tightening dans `hir_builder` : 29 bare-pub → 7 (API externe seule).
- **H-02** 4 sites `dead_code` retirés.

### 2.7 Single-responsibility (catégorie B)

- **B-01** alloc/heap.rs : orchestré via `AllocKind` + 4-phase `build_alloc`.
- **B-02** hir_builder/mod.rs : split landé.
- **B-04** `scope.rs` (298 LOC) : `ScopeEnv` cohérent.
- **B-06** `axle_pipeline` n'existe pas (vacuous).

### 2.8 Tests / prod mixage (catégorie J)

Rejeté — `#[cfg(test)] mod tests` est l'idiome Rust.

---

## 3. Layering vérifié

```
L0 axle_common (no dep)
L1 axle_lexer  | axle_runtime (axle_common only)
L2 axle_parser | axle_ast (≤ L1)
L3 axle_hir    | axle_diagnostics (≤ L2)
L4 axle_sema (≤ L3)
L5 axle_codegen | axle_doc | axle_lsp | axle_stdlib (≤ L4)
L6 axle_cli (binary)
```

**Règles non-négociables** :
- `axle_codegen` ne dépend pas de `axle_sema` et vice-versa.
- `axle_runtime` ne dépend que de `axle_common` (+ libc/parking_lot).
- `axle_common` ne dépend de rien.

Vérif : `tools/check_layers.sh` — 0 violation HEAD courant.

---

## 4. OPEN ITEMS (2 items, P3)

### 4.1 B-03 / B-05 — God-structs `EmitState` (405 LOC) et `LowerCtx` (370 LOC)

Refactor profond identifié roadmap §10.3. Plusieurs étapes field-by-field. **Non bloquant** — cohérents fonctionnellement, juste larges.

### 4.2 E-04 — `lower_*` vs `emit_*` naming inconsistency

Convention : `lower_*` = HIR → `BasicValueEnum` / `Function` ; `emit_*` = side-effect sur le builder. Application ad-hoc au fil des touches (les `lower_<stmt>` suivent un pattern dispatcher cohérent malgré la règle stricte).

---

## 5. Conventions & règles à imposer (CI watchdogs)

| Règle | Watchdog | Statut |
|---|---|---|
| Layers L0-L7 respectés | `tools/check_layers.sh` | ✅ |
| Codegen ne fait pas d'analyse HIR | `tools/check_no_hir_visit_in_codegen.sh` | ✅ |
| Unsupported() count borné (baseline 16) | `tools/check_unsupported_in_codegen.sh` | ✅ |
| Tous les labels LLVM viennent de `labels.rs` | `tools/check_no_inline_ll_label.sh` | ✅ |
| Tous les symboles ABI viennent de `axle_common::abi` | `tools/check_no_inline_abi_symbol.sh` | ✅ |
| Tout message d'erreur sema vient de `error/msg/*.rs` | `tools/check_no_format_in_diag.sh` | ✅ |
| Pas de `format!("{:?}", ty)` dans un diag | `tools/check_no_debug_format_in_diag.sh` | ✅ |
| Pas de `Span::dummy()` en prod | `tools/check_no_dummy_span.sh` | ✅ |
| Tout fichier ≤ 450 LOC hors tests | `tools/check_file_lengths.sh` | ✅ |
| `IdTable` figé après preregister | `assert_unfrozen` runtime | ✅ |
| `mcg.functions` figé après pass 2 | `assert!(!self.functions_frozen)` runtime | ✅ |

---

## 6. Contrat sema → codegen (champs HIR cibles)

| Donnée | Champ HIR | Producteur sema | Statut |
|---|---|---|---|
| Function may throw | `HirFunction::may_throw` | `analysis::may_throw::compute` | ✅ |
| Function purity | `HirProgram::purity` | `analysis::purity::run` | ✅ projeté en `memory(...)` |
| Function termination | `HirProgram::termination` | `analysis::termination::run` | ✅ |
| Tail call sites | `HirProgram::tail_call_sites` | `analysis::tail_call::compute` | ✅ |
| Function uses arena | `HirFunction::uses_arena` | `analysis::arena_usage::compute` | ✅ |
| Ctor inits all fields | `HirFunction::ctor_inits_all` | `analysis::ctor_init::run` | ✅ |
| For-loop outer continue | `HirForOfStmt::has_outer_continue` | `analysis::loop_shape::run` | ✅ |
| ArrayFill / ArrayCopy idiom | Variantes HIR | `transforms::array_idioms::run` | ✅ |
| Slot class (local/param) | `HirLocal::slot_class` | `transforms::slot_class::run` | ✅ |
| Stack vs heap alloc | `HirExprKind::{Heap,Stack}Alloc` | `transforms::escape::promote_*` | ✅ |
| Effective return type (main) | `HirFunction::effective_return_type` | `analysis::main_signature::run` | ✅ |

---

## 7. Métriques

| Métrique | Avant | Maintenant |
|---|---:|---:|
| Fichiers prod > 600 LOC non-organique | 8 | 0 |
| Fichiers prod > 450 LOC hors tests | 41 | 0 (CI gate `check_file_lengths.sh`) |
| `pub` bare items dans `hir_builder` | 29 | 7 (API externe seule) |
| `#[allow(dead_code)]` non documenté | 6 | 0 |
| `format!()` multi-line aux diag | 4 | 0 |
| Builders factorisés (Diamond + LoopFrame) | 0 | 2 |
| `MemoryEffect` variants câblés en LLVM attrs | 1 (None) | 5 |
| CI watchdog scripts | 4 | 9 |
| God-structs identifiés | 2 | 2 (refactor pending §4.1) |
