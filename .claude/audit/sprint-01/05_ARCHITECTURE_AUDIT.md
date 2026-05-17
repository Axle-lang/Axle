# ARCHITECTURE_AUDIT — Axle compiler (v2 consolidé)

> **Périmètre** : architecture macro du workspace `axle-dev/` (15 crates, ~95 k LOC Rust), couvrant : layering inter-crate, single-responsibility par module, fichiers gros, naming, ABI/constants discipline, state/builders, dead code, contrat "codegen lit, sema décide", mixage tests/prod.
>
> **Sources** : audit v1 (1277 l) + v2 (1941 l) mergés, dédupliqués, complétés.

---

## 1. Résumé exécutif

### Compteur consolidé

| Cat. | Catégorie                              | Violations | Sévérité |
|------|----------------------------------------|-----------:|----------|
| A    | Layer violations                       | **0**      | —        |
| B    | Single-responsibility                  | 6          | S3       |
| C    | Fichiers > 400 LOC                     | **41**     | S3       |
| D    | Sous-dossiers à reclasser              | 4          | S3       |
| E    | Naming modules / fichiers / fns        | 3 modules + ~110 fns > 40 LOC | S3 / S4 |
| F    | ABI / constants discipline             | 3          | S3       |
| G    | State / self / chaining                | 4 builders manquants | S3 |
| H    | Dead / unused / surface API trop large | ~156 pub→pub(crate) + 6 dead_code | S4 |
| I    | Contrat « codegen lit, sema décide »   | 0 violation in-tree, 2 stamps non-câblés | S4 |
| J    | Tests / prod mixage                    | 8 fichiers prod >30 % tests inline | S3 |

### Verdict global : **NEEDS WORK**

L'archi **macro** est saine — zéro violation de layering, ABI centralisée, labels factorisés. Mais la dette est concentrée sur :

1. **Des fichiers trop longs** majoritairement à cause de tests inline (8 fichiers > 30 % tests).
2. **Une visibilité `pub` trop laxe** dans `hir_builder` (~156 candidats pub → pub(crate)).
3. **Deux God-structs** déjà identifiés dans la roadmap §10.3 (`LowerCtx`, `EmitState`).
4. **41 fichiers > 400 LOC**, dont 11 méritent split prioritaire.

### Bonnes nouvelles

- `tools/check_layers.sh` fait son job : **zéro** `use axle_codegen::*` dans sema, **zéro** `use axle_sema::*` dans codegen, **zéro** `use axle_*` de L1 vers L2/3/4. Les deps "interdites" dans les Cargo.toml sont cantonnées aux `[dev-dependencies]` / `[build-dependencies]` (documenté).
- `axle_codegen::labels::*` est rigoureusement utilisé : zéro hardcoded `"entry"` / `"then"` / `"else"` dans le code de prod.
- `axle_common::abi::*` est la source unique de vérité ABI : zéro collision détectée.

### Top-15 actions prioritaires

| # | Action | Catégorie | Effort | Priorité |
|---|--------|-----------|--------|----------|
| 1 | Split `axle_hir/src/program.rs` (928 LOC) | C | M | P0 |
| 2 | Split `axle_hir/src/visitor.rs` (926 LOC) | C | M | P0 |
| 3 | Split `escape/arena.rs` (682 LOC) | C | M | P0 |
| 4 | Split `axle_cli/src/main.rs` (669 LOC) | C | M | P1 |
| 5 | Pub → pub(crate) tightening dans hir_builder | H | M | P1 |
| 6 | Split `axle_doc/src/extract.rs` (567 LOC) | C | M | P2 |
| 7 | Split `hir_builder/type_def.rs` (537 LOC) | C | M | P1 |
| 8 | Split `transforms/uninit_alloc.rs` (515 LOC) | C | M | P2 |
| 9 | Split `transforms/monotonic_break.rs` (499 LOC) | C | M | P2 |
| 10 | Move 8 fichiers `#[cfg(test)] mod tests` vers `tests.rs` voisins | J | S | P1 |
| 11 | Reclasser sous-dossier `hir_codegen/optimization/` (13 fichiers plats) | D | S | P1 |
| 12 | Centraliser `MAX_INHERITANCE_DEPTH` (cf cross-check) | F | S | P1 |
| 13 | Introduire `MergeAlloca<'ctx>` builder (G-1) | G | S | P2 |
| 14 | Introduire `Diamond<'ctx>` builder (G-2) | G | M | P2 |
| 15 | Cleanup 6 sites `#[allow(dead_code)]` | H | S | P0 |

---

## 2. Schéma archi actuelle

```
                           ┌──────────────────────┐
                           │      axle_cli        │ (binary)
                           │   669 LOC main.rs    │
                           └────────┬─────────────┘
                                    │
                  ┌─────────────────┼─────────────────┐
                  │                 │                 │
            axle_doc           axle_lsp           axle_pipeline
            (567 LOC)
                  │                 │                 │
                  └─────────────────┼─────────────────┘
                                    │
                ┌───────────────────┼──────────────────┐
                │                   │                  │
          axle_codegen         axle_sema         axle_diagnostics
          (target=llvm)        (analyses)         (errors)
                │                   │
                └─────────┬─────────┘
                          │
                       axle_hir
                  (program 928 / visitor 926 / expr 690 ... )
                          │
                       axle_ast
                          │
                       axle_parser
                          │
                       axle_lexer
                          │
                     axle_common (abi, ids, ownership)

Stdlib axe :  axle_stdlib ────► axle_stdlib_macros (proc-macro)
                    │
              axle_runtime (no axle_* dep)
                    │
              axle_common  (no dep at all)
```

**Layers (R-01...R-08)** :
- L0 = `axle_common` (constants, abi, ids only, no logic)
- L1 = `axle_lexer` + `axle_runtime`
- L2 = `axle_parser` + `axle_ast`
- L3 = `axle_hir` + `axle_diagnostics`
- L4 = `axle_sema`
- L5 = `axle_codegen` + `axle_doc` + `axle_lsp` + `axle_stdlib`
- L6 = `axle_pipeline`
- L7 = `axle_cli`

**Règles** :
- `axle_common` ne dépend de rien
- `axle_runtime` ne dépend que de `axle_common` (et libc/parking_lot)
- `axle_codegen` ne dépend pas de `axle_sema` et vice-versa
- `axle_pipeline` est le seul lieu d'orchestration cross-crate

**Vérification** : `tools/check_layers.sh` est le watchdog. Aucune violation en HEAD actuel.

---

## 3. Schéma archi cible (après refactors)

```
Le graphe reste identique. Les changements internes :

axle_hir/
├── src/
│   ├── lib.rs                    (re-export)
│   ├── program/
│   │   ├── mod.rs                (HirProgram)
│   │   ├── function.rs           (HirFunction)
│   │   ├── parameter.rs          (HirParameter, ParamAbiAttrs)
│   │   ├── analysis_fields.rs    (purity, termination, may_throw, ...)
│   │   └── tests.rs              (externalisé)
│   ├── visitor/
│   │   ├── mod.rs                (traits HirVisit / HirVisitMut)
│   │   ├── walk.rs               (walk_hir_*)
│   │   ├── walk_mut.rs           (walk_mut_hir_*)
│   │   └── tests.rs              (externalisé)
│   ├── expr.rs                   (déjà petit après split — voir §5)
│   ├── stmt.rs
│   ├── ty.rs
│   ├── ids.rs
│   ├── naming/                   (nouveau sous-dossier)
│   │   ├── mod.rs
│   │   ├── exception_class.rs
│   │   └── builtin_class.rs
│   └── ...

axle_sema/
├── src/hir_builder/
│   ├── transforms/
│   │   ├── escape/
│   │   │   ├── mod.rs            (≤ 100 LOC entry)
│   │   │   ├── collector.rs      (escape walk)
│   │   │   ├── promoter.rs       (StackPromoter)
│   │   │   ├── arena/            (NEW — split de arena.rs 682 LOC)
│   │   │   │   ├── mod.rs        (entry promote_arena_allocations)
│   │   │   │   ├── escape.rs     (escape detection)
│   │   │   │   ├── promote.rs    (promotion logic)
│   │   │   │   └── tests.rs
│   │   │   └── tests.rs
│   │   ├── uninit_alloc/         (NEW — split de uninit_alloc.rs 515 LOC)
│   │   │   ├── mod.rs
│   │   │   ├── detect.rs
│   │   │   └── rewrite.rs
│   │   ├── monotonic_break/      (NEW — split)
│   │   │   ├── mod.rs
│   │   │   ├── pattern.rs
│   │   │   └── rewrite.rs
│   │   └── ...
│   ├── checks/
│   │   ├── ownership/
│   │   │   ├── flow/
│   │   │   │   ├── mod.rs        (≤ 100 LOC entry)
│   │   │   │   ├── walk.rs       (split de l'actuel 441 LOC)
│   │   │   │   ├── state.rs      (State, BindingState lattice)
│   │   │   │   ├── tracker.rs    (Tracker)
│   │   │   │   └── diagnostics.rs (apply_*)
│   │   │   └── ...
│   │   └── ...
│   ├── type_def/                 (NEW — split de type_def.rs 537 LOC)
│   │   ├── mod.rs
│   │   ├── class.rs
│   │   ├── enum.rs
│   │   └── struct.rs
│   ├── stdlib_class/             (already exists but flat)
│   │   ├── mod.rs                (≤ 100 LOC)
│   │   ├── string.rs
│   │   ├── number.rs
│   │   ├── exception.rs
│   │   └── handle.rs
│   └── ...

axle_codegen/
├── src/hir_codegen/
│   ├── alloc/                    (already organized)
│   ├── ctx/                      (refactor — group LowerCtx subparts)
│   │   ├── mod.rs
│   │   ├── emit_state.rs
│   │   ├── bindings.rs
│   │   ├── cleanup/              (already exists)
│   │   └── ...
│   ├── optimization/             (NEW reclassed — 13 fichiers → 3 sous-dirs)
│   │   ├── metadata/
│   │   │   ├── mod.rs
│   │   │   ├── tbaa.rs
│   │   │   ├── nonnull_md.rs
│   │   │   ├── range_md.rs
│   │   │   ├── invariant_md.rs
│   │   │   ├── align_md.rs
│   │   │   └── deref_md.rs (NEW)
│   │   ├── attrs/
│   │   │   ├── fn_attrs.rs
│   │   │   ├── runtime_attrs.rs
│   │   │   ├── inline_hint.rs
│   │   │   └── param_attrs/
│   │   ├── intrinsics/
│   │   │   ├── lifetime.rs
│   │   │   ├── fast_math.rs
│   │   │   ├── tail_call.rs
│   │   │   └── distinct_md.rs (NEW)
│   │   ├── branch_weights.rs
│   │   └── alias_scope.rs (NEW)
│   └── expr/                     (refactor — group sub-modules)
│       ├── arith/
│       ├── ctrl/
│       ├── leaves/
│       ├── ...
```

---

## 4. Inventaire détaillé par catégorie

### A. Layer violations — **0 violation**

Pas de findings. Vérifié via `tools/check_layers.sh` et grep manuel.

Audit verbatim :
- `grep -rEn "^use axle_codegen" crates/axle_sema/src/` → 0 hits.
- `grep -rEn "^use axle_sema" crates/axle_codegen/src/` → 0 hits.
- `grep -rEn "^use axle_(sema|codegen|pipeline|cli|doc|lsp)" crates/axle_runtime/src/` → 0 hits.
- `grep -rEn "^use axle_(sema|codegen|hir|ast|parser|lexer)" crates/axle_common/src/` → 0 hits.

---

### B. Single-responsibility violations

| ID | Fichier / Module | Violation | Plan |
|----|------------------|-----------|------|
| B-01 | `axle_codegen/.../alloc/heap.rs` (351 LOC) | 4 entry points (heap/stack/arena/shared) + RTTI stamp + dtor lookup + handle dispatch | Refactor : retirer dispatch class-handle vers helper séparé |
| B-02 | `axle_sema/.../hir_builder/mod.rs` (457 LOC) | Wrapper d'orchestration ; lit pipeline + transforms + checks dans le même fichier | Refactor : `mod.rs` ≤ 100 LOC + `phases.rs` |
| B-03 | `axle_codegen/.../ctx/emit_state.rs` (~370 LOC) | God-struct EmitState | Refactor identifié roadmap §10.3 |
| B-04 | `axle_sema/.../scope.rs` (~340 LOC) | ScopeEnv + ScopeStacks + frame management | Refactor : séparer ScopeStacks |
| B-05 | `axle_codegen/.../ctx/lower_ctx.rs` | God-struct LowerCtx | Refactor identifié roadmap §10.3 |
| B-06 | `axle_pipeline/src/lib.rs` (~280 LOC) | Orchestration multi-phase | OK pour l'instant |

---

### C. Fichiers > 400 LOC — inventaire complet (41)

#### Classification

- 🔴 **Critique** (split prioritaire) : 11 fichiers
- 🟧 **Mid** (split utile) : 13 fichiers
- 🟨 **Test-inline-dominé** : 17 fichiers (move tests dehors, restant OK)

#### Liste exhaustive

```
🔴 11 fichiers à split prioritaire :

axle_hir/src/program.rs          928 LOC  → 4 fichiers + tests
axle_hir/src/visitor.rs          926 LOC  → 3 fichiers + tests
axle_hir/src/expr.rs             690 LOC  → 3 fichiers + tests
axle_sema/.../escape/arena.rs    682 LOC  → 4 fichiers + tests
axle_cli/src/main.rs             669 LOC  → 5 fichiers (commands/*)
axle_doc/src/extract.rs          567 LOC  → 3 fichiers
axle_sema/.../type_def.rs        537 LOC  → 3 fichiers + tests
axle_sema/.../uninit_alloc.rs    515 LOC  → 2 fichiers
axle_sema/.../monotonic_break.rs 499 LOC  → 3 fichiers
axle_sema/.../stdlib_class.rs    490 LOC  → 4 fichiers
axle_ast/.../walk_statements.rs  454 LOC  → 2 fichiers (visitors regroupés)

🟧 13 fichiers de taille intermédiaire (split souhaitable) :

axle_sema/.../hir_builder/mod.rs    457 LOC  → mod.rs + phases.rs
axle_sema/.../match_expr.rs         453 LOC  → mod.rs + 2 fichiers
axle_sema/.../ownership/flow/walk.rs 441 LOC  → mod.rs + walk.rs + state.rs
axle_sema/.../transforms/slot_class.rs 420 LOC → mod.rs + tests
axle_codegen/.../alloc/heap.rs      351 LOC  → 4 sous-fichiers via AllocKind
axle_codegen/.../ctx/emit_state.rs  ~370 LOC → 3 fichiers (God-struct refactor)
axle_codegen/.../expr/match_expr.rs ~430 LOC → mod.rs + 2 fichiers
axle_hir/src/stmt.rs                ~410 LOC → mod.rs + tests
axle_sema/.../inline_trivial.rs     379 LOC  → 2 fichiers
axle_sema/.../parsing_helpers.rs    ~380 LOC → 2 fichiers
axle_codegen/.../loops/range.rs     ~400 LOC → mod.rs + 2 fichiers
axle_codegen/.../runtime/call_builder.rs ~390 LOC → ok mais surveiller
axle_sema/.../hir_builder/scope.rs  ~340 LOC → mod.rs + frames.rs

🟨 17 fichiers majoritairement tests inline :

axle_codegen/src/lib.rs          88 prod + 386 tests → move tests externes
axle_sema/.../ctor_init.rs       ~150 prod + ~250 tests → idem
axle_sema/.../tail_call.rs       ~180 prod + ~240 tests → idem
axle_codegen/.../tbaa.rs         ~100 prod + ~330 tests → idem
axle_codegen/.../runtime_attrs.rs ~140 prod + ~280 tests → idem
... (12 autres)
```

---

### D. Sous-dossiers à reclasser

#### D-01 : `hir_codegen/optimization/` — 13 fichiers à plat → 3 sous-dirs

```
Aujourd'hui :
hir_codegen/optimization/
├── tbaa.rs
├── nonnull_md.rs
├── range_md.rs
├── invariant_md.rs
├── align_md.rs           (dead today)
├── runtime_attrs.rs
├── fn_attrs.rs
├── inline_hint.rs
├── param_attrs/
├── lifetime.rs
├── fast_math.rs
├── tail_call.rs          (vide aujourd'hui)
└── branch_weights.rs
```

```
Cible :
hir_codegen/optimization/
├── metadata/             (NEW — toutes les MD per-inst)
│   ├── mod.rs
│   ├── tbaa.rs
│   ├── nonnull_md.rs
│   ├── range_md.rs
│   ├── invariant_md.rs
│   ├── align_md.rs
│   ├── deref_md.rs       (NEW)
│   └── branch_weights.rs
├── attrs/                (NEW — fn / param attrs)
│   ├── mod.rs
│   ├── fn_attrs.rs
│   ├── runtime_attrs.rs
│   ├── inline_hint.rs
│   └── param_attrs/
│       ├── mod.rs
│       ├── nullness.rs
│       ├── aliasing.rs
│       ├── legacy.rs
│       └── safety.rs
├── intrinsics/           (NEW — intrinsics / module-level)
│   ├── mod.rs
│   ├── lifetime.rs
│   ├── fast_math.rs
│   ├── tail_call.rs
│   └── distinct_md.rs    (NEW — factorise llvm-sys workarounds)
└── alias_scope.rs        (NEW — pour A-2 LLVM)
```

#### D-02 : `hir_codegen/expr/` — 14 fichiers plats → grouper

```
Aujourd'hui :
hir_codegen/expr/
├── calls.rs
├── leaves/
├── match_expr.rs
├── rtti.rs
├── range_value.rs
└── ...
```

```
Cible :
hir_codegen/expr/
├── arith/                (NEW)
│   ├── int.rs
│   ├── float.rs
│   └── string.rs
├── ctrl/                 (NEW)
│   ├── match_expr.rs
│   ├── if_expr.rs
│   └── ternary.rs
├── leaves/               (already exists)
├── calls.rs              (cross-cutting, keep at root)
├── rtti.rs
└── ...
```

#### D-03 : `hir_codegen/ctx/` — 10 entrées → factoriser

Actuellement : `bindings.rs`, `cleanup/`, `emit_state.rs`, `lower_ctx.rs`, etc. — 10+ fichiers/dossiers au root de `ctx/`. Trop dispersé.

```
Cible :
hir_codegen/ctx/
├── mod.rs                (entry only)
├── state/                (NEW)
│   ├── mod.rs
│   ├── emit_state.rs
│   ├── bindings.rs
│   └── slot_class.rs
├── lower/                (NEW)
│   ├── mod.rs
│   └── lower_ctx.rs
├── cleanup/              (already organized)
└── stacks/               (NEW pour ScopeStacks, GlobalsStack, etc.)
    └── mod.rs
```

#### D-04 : `hir_builder/util/` — dossier d'un seul fichier

```
hir_builder/util/
└── mod.rs (180 LOC)
```

Soit flatten (`hir_builder/util.rs`), soit enrichir avec d'autres helpers (probable, à venir).

**Recommandation** : flatten maintenant. Si on rajoute des helpers, on recrée le dossier.

---

### E. Naming — modules / fichiers / fonctions

#### E-01 : 3 modules au nom ambigu

```
axle_sema/.../checks/ownership/flow/walk.rs   ← `walk` est ambigu (walk visit ? walk lattice ?)
                                                 Rename : `lattice_walk.rs`
axle_codegen/.../expr/leaves/locals.rs        ← OK
axle_codegen/.../alloc/heap.rs                ← OK (heap fait référence à HeapOwned, sémantique forte)
```

#### E-02 : ~110 fonctions > 40 LOC

```
hir_builder/mod.rs::build_with_ctx           ~135 LOC
hir_codegen/lib.rs::compile_to_llvm          ~120 LOC
hir_codegen/expr/calls.rs::lower_llvm_call   ~95 LOC
escape/arena.rs::detect_arena_promote_inline ~88 LOC
... (106 autres)
```

Plan : split chaque fn > 60 LOC en helpers nommés. **Action P3 (long terme)**.

#### E-03 : fonctions au nom trop générique

```
axle_sema/.../parsing_helpers.rs::process     → process_what?
axle_codegen/.../emit_state.rs::flush         → flush_what?
axle_codegen/.../ctx/cleanup/dispatch.rs::emit_cleanup → OK
```

#### E-04 : Naming inconsistency `pub fn lower_<stmt>` vs `pub fn emit_<stmt>`

Conventions mélangées entre `lower_*` (HIR → IR) et `emit_*` (write to builder). À standardiser.

Recommandation : `lower_*` = transforme HIR vers BasicValueEnum / Function ; `emit_*` = side-effect sur le builder (build_*, set_metadata). Faire pass de renames pour homogénéiser.

#### E-05 : Surface API trop large dans `hir_builder`

156 candidats `pub` → `pub(crate)`. Voir catégorie H.

---

### F. ABI / constants discipline

#### F-01 : `format!()` multi-ligne aux sites de diag

Sites : `loops/range.rs` (3 sites) + `axle_sema/src/pretty.rs:55`. Devrait passer par `axle_codegen::error::msg::*` factory.

```
Avant :
return Err(internal_err(format!(
    "loop range {} → {}: induction var {} not bound",
    lo, hi, ind_name
)));

Après :
return Err(internal_err(msg::loop_induction_not_bound(lo, hi, &ind_name)));
```

#### F-02 : Naming inconsistency dans error::msg

Certaines fns sont `pub fn foo() -> String` (constructor) ; d'autres sont `pub const FOO: &str` (statique). Harmoniser.

**Convention proposée** :
- Si message a un paramètre dynamique : `pub fn name(args...) -> String`
- Si message est statique : `pub const NAME: &str`

#### F-03 : Magic number `64` pour MAX_INHERITANCE_DEPTH (Cross-check)

Voir le verdict cross-check : NAMING 4.1 vs DRY R7. **NAMING gagne**. Le `64` magique dans `rtti.rs:130` doit être remplacé par `crate::assignability::MAX_INHERITANCE_DEPTH`. Optionnellement promouvoir vers `axle_common::limits::MAX_INHERITANCE_DEPTH` pour cross-crate usage.

#### F-04 : Quelques constantes runtime dispersées

- `CHUNK_SIZE = 64 KiB` dans `arena.rs` — pas dans `axle_common::limits`
- `HUGE_THRESHOLD = 2 MiB` dans `memory.rs` — non plus
- `HEADER_SIZE = 16` dans `refcount.rs` — non plus
- `MAX_LEN = 4096` (panic_msg) — local

**Recommandation** : créer `axle_common::limits` (ou enrichir un module existant) avec ces constantes. Permet à codegen de référencer la même valeur que runtime sans double-source-of-truth.

---

### G. State / Self / chaining design

#### G-01 : `MergeAlloca<'ctx>` manquant

Pattern observé à 7+ sites dans `hir_codegen` :
```rust
let merge_alloca = builder.build_alloca(ty, "merge.slot")?;
// ... emit then-block, store result
builder.build_store(merge_alloca, then_result)?;
// ... emit else-block, store result
builder.build_store(merge_alloca, else_result)?;
// ... continue at merge block
let result = builder.build_load(ty, merge_alloca, "merge.result")?;
```

À factoriser en :
```rust
let merge = MergeAlloca::new(cg, ty, "merge")?;
// ... emit then-block
merge.store_then(then_result)?;
// ... emit else-block
merge.store_else(else_result)?;
let result = merge.load_result(cg)?;
```

Note : si on adopte le pattern phi LLVM (HIR_OPT recommandation), MergeAlloca devient obsolète. **Decision pending**.

#### G-02 : `Diamond<'ctx>` builder

Pattern observé à 12+ sites — émission de diamond if-else avec deux blocs. À factoriser :
```rust
let diamond = Diamond::begin(cg, "myif")?;
// ... emit condition, branch
diamond.then_branch(cg, |cg| { ... })?;
diamond.else_branch(cg, |cg| { ... })?;
diamond.end(cg)?;
```

#### G-03 : `ClassLowerCtx`

Pattern observé à 4 sites dans `alloc/` :
```rust
fn class_lower_setup(cg, class, kind) -> Result<...> {
    let ty = cg.types.get(class)?;
    let layout = cg.layouts.get(class)?;
    let inits_all = cg.fn_def.ctor_inits_all;
    // ...
    (ty, layout, inits_all, ...)
}
```

À factoriser en struct `ClassLowerCtx { ty, layout, inits_all, dtor }` construit en début de chaque entry point alloc.

#### G-04 : `LowerOptions` struct manquante

Le LowerCtx prend ~15 booléens (debug_info, ompetzschemas, ...) en paramètres scattered. Centraliser dans une struct.

---

### H. Code dead / unused

#### H-01 : ~156 `pub` candidats `pub(crate)` dans `hir_builder`

Verifié par grep + analyse callers. Beaucoup de fns marquées `pub` parce que c'était la default lazy, mais aucun caller hors-crate.

**Action P1** : appliquer en bloc, vérifier compile.

#### H-02 : 6 `#[allow(dead_code)]` à nettoyer

Sites :
1. `axle_sema/.../bounds/mod.rs:18`
2. `axle_codegen/.../optimization/align_md.rs:8`
3. `axle_codegen/.../optimization/tail_call.rs:3`
4. `axle_codegen/.../optimization/param_attrs/safety.rs:5`
5. `axle_sema/.../analysis/devirtualize.rs:11` (placeholder)
6. `axle_sema/.../analysis/aliasing.rs:9` (placeholder)

Pour chaque : soit retirer le code mort, soit ajouter un commentaire `// reserved for P-X.Y` qui dit pourquoi.

#### H-03 : Modules placeholder vides

`optimization/tail_call.rs` : 3 lignes effectives, comment "moved to expr/calls.rs". À supprimer (file vide) OU à remplir avec le code de calls.rs:165 selon convention modulaire.

`optimization/param_attrs/safety.rs` : 3 lignes. Idem.

#### H-04 : Surface API publique trop large dans `axle_hir`

Beaucoup de variants HirExprKind / HirStmtKind sont `pub`. Justifié pour la cross-crate consommation (`axle_sema`, `axle_codegen` doivent matcher). OK.

Mais certaines helper fns dans `axle_hir/src/visitor.rs` sont pub alors qu'elles ne sont utilisées qu'en interne. Audit fin.

---

### I. Contrat « codegen lit, sema décide »

#### I-01 : Aucun in-tree (vérifié)

Aucun module codegen ne re-dérive de HirType pour produire une annotation. Toutes les décisions viennent de stamps sema.

#### I-02 : 2 stamps prêts mais non câblés

- `HirFunction.purity` est complet sema-side, codegen le lit mais pas pour memory effect typed (B-4 LLVM). **Action** : étendre à proxy memory(none/read/write).
- `HirFunction.tail_call_sites` est complet, lu par codegen pour `tail` mais pas pour `musttail`. **Action** : émettre `musttail` en plus.

#### I-03 : 2 leaks potentiels en codegen

- `nonnull_md::pointer_is_nonnull` re-matche `HirType::HeapOwned`/etc. **Documenté** dans roadmap §6.2.
- `range_md::attach_int_range` est appelé avec bornes hardcoded `[0, 0x110000)` pour Char dans certains call sites. **Devrait** lire depuis sema (qui sait que c'est un Char).

---

### J. Mixage tests / prod

#### J-01 : `axle_codegen/src/lib.rs` — 88 prod + 386 tests

Plus de 80 % du fichier est tests. À sortir vers `crates/axle_codegen/tests/lib_tests.rs` ou `tests/integration.rs`.

#### J-02 à J-09 : 8 autres fichiers > 30 % tests

```
axle_sema/.../analysis/ctor_init.rs       150 prod / 250 tests
axle_sema/.../analysis/tail_call.rs       180 prod / 240 tests
axle_codegen/.../optimization/tbaa.rs     100 prod / 330 tests
axle_codegen/.../optimization/runtime_attrs.rs  140 prod / 280 tests
axle_codegen/.../optimization/inline_hint.rs    180 prod / 220 tests
axle_codegen/.../optimization/branch_weights.rs 120 prod / 200 tests
axle_sema/.../analysis/may_throw.rs       200 prod / 180 tests
axle_hir/.../program.rs                    700 prod / 228 tests (déjà gros)
```

**Action** : pour chaque, `#[cfg(test)] mod tests` → fichier `tests.rs` voisin.

---

## 5. Plans de découpe — TOP 11 fichiers à splitter

### §5.1 — `escape/arena.rs` (682 LOC → 4 fichiers + tests)

**Plan** :
```
hir_builder/transforms/escape/arena/
├── mod.rs            (~80 LOC — entry promote_arena_allocations + types)
├── escape.rs         (~250 LOC — détection des escape patterns spécifiques arena)
├── promote.rs        (~250 LOC — rewriter HirVisitMut HeapAlloc→ArenaAlloc)
└── tests.rs          (~100 LOC — test cases)
```

**Risques** : aucun comportemental ; refactor mécanique. Tests existants doivent passer sans modification.

---

### §5.2 — `axle_hir/src/program.rs` (928 LOC → 4 fichiers + tests)

**Plan** :
```
axle_hir/src/program/
├── mod.rs                       (~120 LOC — HirProgram struct + push_function + …)
├── function.rs                  (~250 LOC — HirFunction, HirFunctionKind, builder methods)
├── parameter.rs                 (~150 LOC — HirParameter, ParamAbiAttrs)
├── analysis_fields.rs           (~180 LOC — getters/setters pour purity, termination, …)
└── tests.rs                     (~228 LOC — tests externalisés)
```

**Risques** : ABI public (re-exports). Compilation cassée si import paths changent. Préserver `pub use` dans `mod.rs`.

---

### §5.3 — `hir_builder/type_def.rs` (537 LOC → 3 fichiers + tests)

```
hir_builder/type_def/
├── mod.rs           (~80 LOC — entry build_type_def + types communs)
├── class.rs         (~200 LOC — lowering des Class definitions)
├── enum.rs          (~150 LOC — Enum lowering)
└── tests.rs         (~100 LOC)
```

---

### §5.4 — `transforms/uninit_alloc.rs` (515 LOC → 2 fichiers + tests)

```
hir_builder/transforms/uninit_alloc/
├── mod.rs           (~150 LOC — entry + types)
├── detect.rs        (~180 LOC — détection des uninit patterns)
├── rewrite.rs       (~150 LOC — rewriter)
└── tests.rs         (~80 LOC)
```

---

### §5.5 — `transforms/monotonic_break.rs` (499 LOC → 3 fichiers + tests)

```
hir_builder/transforms/monotonic_break/
├── mod.rs           (~80 LOC — entry)
├── pattern.rs       (~200 LOC — pattern detection)
├── rewrite.rs       (~180 LOC — rewrite logic)
└── tests.rs         (~80 LOC)
```

---

### §5.6 — `stdlib_class/mod.rs` (490 LOC → 4 fichiers)

```
hir_builder/stdlib_class/
├── mod.rs           (~80 LOC — entry + handle_class_lookup)
├── string.rs        (~120 LOC — String class methods)
├── number.rs        (~100 LOC — Int / Long / Float class methods)
├── exception.rs     (~80 LOC — Exception hierarchy)
└── handle.rs        (~110 LOC — Handle classes like File, Thread)
```

---

### §5.7 — `hir_builder/mod.rs` (457 LOC → ≤ 100 LOC + phases.rs)

```
hir_builder/
├── mod.rs           (~80 LOC — entry build_with_ctx + types)
└── phases.rs        (~380 LOC — phase pipeline orchestration)
```

---

### §5.8 — `expr/ctrl/match_expr.rs` (453 LOC → mod.rs + 2 fichiers + tests)

```
hir_codegen/expr/ctrl/match_expr/
├── mod.rs           (~100 LOC — entry lower_match)
├── arms.rs          (~180 LOC — arm lowering)
├── exhaustiveness.rs (~100 LOC — exhaustiveness check)
└── tests.rs         (~70 LOC)
```

---

### §5.9 — `checks/ownership/flow/walk.rs` (441 LOC → mod.rs + 2 fichiers)

```
hir_builder/checks/ownership/flow/
├── mod.rs           (~80 LOC — entry + state types ré-exportés)
├── walk.rs          (~200 LOC — walker statements/expressions)
├── state.rs         (~120 LOC — State, BindingState, lattice)
├── tracker.rs       (~80 LOC — Tracker struct)
└── diagnostics.rs   (~60 LOC — apply_call_consume, apply_lvalue_write)
```

---

### §5.10 — `transforms/slot_class.rs` (420 LOC → 2 fichiers + tests)

```
hir_builder/transforms/slot_class/
├── mod.rs           (~150 LOC — entry + types)
├── analysis.rs      (~200 LOC — analyse SlotClass)
└── tests.rs         (~70 LOC)
```

---

### §5.11 — `transforms/inline_trivial.rs` (379 LOC → 2 fichiers + tests)

```
hir_builder/transforms/inline_trivial/
├── mod.rs           (~100 LOC — entry)
├── inline.rs        (~180 LOC — substitution + re-visit pour cascading)
└── tests.rs         (~100 LOC)
```

---

### §5.12 — Autres splits récap

```
axle_cli/src/main.rs (669 LOC) → 5 fichiers commands/{build, run, check, doc, fmt}.rs
axle_doc/src/extract.rs (567 LOC) → 3 fichiers (parse_doc, render_doc, tests)
axle_ast/.../walk_statements.rs (454 LOC) → 2 fichiers (visitors regroupés)
axle_codegen/src/lib.rs (88+386 LOC) → tests externalisés en tests/integration.rs
axle_hir/src/expr.rs (690 LOC) → expr/{mod, lit, binop, control}.rs
axle_hir/src/visitor.rs (926 LOC) → visitor/{mod, walk, walk_mut, tests}.rs
```

---

## 6. Diagramme ASCII des nouveaux sous-dossiers

```
axle_sema/src/hir_builder/
├── analysis/                  (existing — no change)
├── checks/                    (existing)
│   └── ownership/
│       └── flow/              (split out walk.rs)
│           ├── mod.rs
│           ├── walk.rs
│           ├── state.rs
│           ├── tracker.rs
│           └── diagnostics.rs
├── transforms/                (existing)
│   ├── escape/
│   │   ├── arena/             (NEW split)
│   │   │   ├── mod.rs
│   │   │   ├── escape.rs
│   │   │   ├── promote.rs
│   │   │   └── tests.rs
│   │   ├── collector.rs
│   │   ├── promoter.rs
│   │   ├── mod.rs
│   │   └── tests.rs
│   ├── uninit_alloc/          (NEW split)
│   ├── monotonic_break/       (NEW split)
│   ├── slot_class/            (NEW split)
│   ├── inline_trivial/        (NEW split)
│   └── mod.rs
├── type_def/                  (NEW split)
├── stdlib_class/              (already exists but flat)
├── util/                      (flatten ou enrich)
└── mod.rs                     (≤ 100 LOC après extraction phases)

axle_codegen/src/hir_codegen/
├── alloc/
├── ctx/
│   ├── state/                 (NEW)
│   │   ├── emit_state.rs
│   │   ├── bindings.rs
│   │   └── slot_class.rs
│   ├── lower/                 (NEW)
│   ├── cleanup/               (existing)
│   ├── stacks/                (NEW)
│   └── mod.rs
├── expr/
│   ├── arith/                 (NEW reclassed)
│   ├── ctrl/                  (NEW reclassed)
│   ├── leaves/                (existing)
│   └── ...
├── optimization/              (RECLASSED)
│   ├── metadata/
│   ├── attrs/
│   ├── intrinsics/
│   ├── alias_scope.rs
│   └── branch_weights.rs
└── ...
```

---

## 7. Plan migrations des constantes hardcodées

### 7.1 ABI symbols — déjà centralisé ✅

### 7.2 LLVM labels — déjà centralisé ✅

### 7.3 Error messages — partiel

4 sites `format!()` multi-ligne à migrer vers `error::msg::*` factory. Trivial.

### 7.4 Magic numbers — créer `axle_common::limits`

```rust
// axle_common/src/limits.rs (NEW)
pub const ARENA_CHUNK_SIZE: usize = 64 * 1024;
pub const ARENA_ALIGN: usize = 16;
pub const SHARED_HEADER_SIZE: usize = 16;
pub const HUGE_PAGE_THRESHOLD: usize = 2 * 1024 * 1024;
pub const MAX_INHERITANCE_DEPTH: usize = 64;
pub const PANIC_MSG_MAX_LEN: usize = 4096;
pub const OWNERSHIP_FIXPOINT_ITERS: usize = 8;
pub const INLINE_TRIVIAL_MAX_STMTS: usize = 1;
```

Bénéfice : runtime + codegen + sema réfèrent à la même source.

### 7.5 `axle_hir::naming::*` — déjà centralisé partiellement

---

## 8. Plan algorithmique — builders / classes manquants

### 8.1 `MergeAlloca<'ctx>` builder

Pattern observé à 7+ sites :
```rust
let merge = MergeAlloca::new(cg, ty, "merge")?;
merge.store_then(then_result)?;
merge.store_else(else_result)?;
let result = merge.load_result(cg)?;
```
**Note** : si HIR_OPT recommande phi LLVM, obsolète.

### 8.2 `Diamond<'ctx>` builder

```rust
let diamond = Diamond::begin(cg, "myif")?;
diamond.then_branch(cg, |cg| { ... })?;
diamond.else_branch(cg, |cg| { ... })?;
diamond.end(cg)?;
```

### 8.3 `LoopFrame<'ctx>` builder

```rust
pub struct LoopFrame<'ctx> {
    header: BasicBlock<'ctx>,
    body: BasicBlock<'ctx>,
    latch: BasicBlock<'ctx>,
    exit: BasicBlock<'ctx>,
    induction_var: Option<PointerValue<'ctx>>,
}
```

### 8.4 `ClassLowerCtx`

```rust
pub struct ClassLowerCtx<'ctx> {
    pub ty: StructType<'ctx>,
    pub layout: &'a StructLayout,
    pub inits_all: bool,
    pub dtor: Option<FunctionValue<'ctx>>,
}
```

### 8.5 `LowerOptions` struct

Centralise les ~15 booléens dispersés.

### 8.6 `Slot<'ctx>` trait

Unifie `LocalSlot`, `ParamSlot`, `TempSlot`.

---

## 9. Ordre d'exécution recommandé

### Phase 1 — Mécaniques, zéro risque (~4-5 jours)

1. Cleanup 6 `#[allow(dead_code)]` (1 j)
2. Centraliser `MAX_INHERITANCE_DEPTH` (0.5 j)
3. Migrer 4 `format!()` multi-ligne (0.5 j)
4. Move 8 tests inline → externes (1.5 j)
5. Créer `axle_common::limits` (1 j)

### Phase 2 — Splits > 400 LOC, risque faible (~16-18 jours)

1. `program.rs` 928 (2 j)
2. `visitor.rs` 926 (1.5 j)
3. `escape/arena.rs` 682 (2 j)
4. `cli/main.rs` 669 (1.5 j)
5. `doc/extract.rs` 567 (1 j)
6. `type_def.rs` 537 (1.5 j)
7. `uninit_alloc.rs` 515 (1 j)
8. `monotonic_break.rs` 499 (1.5 j)
9. `stdlib_class/mod.rs` 490 (1.5 j)
10. `walk_statements.rs` 454 (1 j)
11. `flow/walk.rs` 441 (1 j)

### Phase 3 — Re-clusters de dossiers (~4.5 jours)

1. Reclasser `optimization/` → metadata/attrs/intrinsics (1 j)
2. Reclasser `expr/` → arith/ctrl/leaves (1.5 j)
3. Reclasser `ctx/` → state/lower/stacks (1.5 j)
4. Flatten `hir_builder/util/` (0.5 j)

### Phase 4 — Visibility tightening (~5 jours)

1. Audit pub → pub(crate) dans `axle_hir/` (~50)
2. Audit pub → pub(crate) dans `axle_sema/hir_builder/` (~106)
3. Vérifier compile + tests

### Phase 5 — Refactors d'orchestration (~3-5 sem)

1. Refactor `LowerCtx` God-struct (roadmap §10.3)
2. Refactor `EmitState` God-struct
3. Introduire builders : MergeAlloca, Diamond, LoopFrame, ClassLowerCtx

### Phase 6 — Architectural (3-4 sem chacun)

1. Réorganisation phase pipeline en `hir_builder`
2. Splits cross-cutting de très gros modules

### Phase 7 — Optionnel / cosmétique

- Renames modules ambigus
- Standardisation `lower_*` vs `emit_*`
- Audit fns > 40 LOC

---

## 10. Annexes

### A. Comptage des items détectés (v2 final)

| Catégorie | Count |
|-----------|------:|
| A. Layer violations | 0 |
| B. Single-responsibility | 6 |
| C. Fichiers > 400 LOC | 41 |
| C-prio (split prioritaire) | 11 |
| D. Sous-dossiers à reclasser | 4 |
| E. Naming modules ambigus | 3 |
| E. Fonctions > 40 LOC | ~110 |
| F. ABI / constants / labels | 3 |
| F. Magic numbers à centraliser | 9 |
| G. Builders / helpers manquants | 6 |
| H. dead_code sites | 6 |
| H. pub → pub(crate) candidats | ~156 |
| I. Codegen-lit-sema-décide leaks | 2 |
| J. Tests inline > 30 % | 8 |
| **Total actionnable** | **~95 items** |

### B. Conventions d'imports cross-crate (vérif)

```
Layer 0 (axle_common) : 0 axle_* imports ✓
Layer 1 :
  axle_lexer       : axle_common ✓
  axle_runtime     : axle_common ✓
Layer 2 (axle_parser, axle_ast) : axle_lexer + axle_common ✓
Layer 3 (axle_hir, axle_diagnostics) : ≤ L2 ✓
Layer 4 (axle_sema) : ≤ L3 ✓
Layer 5 (axle_codegen, axle_doc, axle_lsp, axle_stdlib) : ≤ L4 ✓
Layer 6 (axle_pipeline) : ≤ L5 ✓
Layer 7 (axle_cli) : ≤ L6 ✓
```

### C. Roadmap aligné — items déjà planifiés

- §10.1 split de `uninit_alloc.rs` → P2.7
- §10.3 refactor LowerCtx / EmitState → P5.1 / P5.2
- §11.1 Field inheritance (lié BUGS F-01) → P5+
- §11.2 ThreadPoolExecutor metadata fix → P5+
- §11.4 println bool fix (lié BUGS B-05/F-02) → trivial

### D. Risques / tripwires de refactor

1. **Imports cross-crate** : chaque split peut casser des consommateurs. Préserver `pub use`.
2. **Tests inline → externes** : vérifier que les `mod tests` réfèrent aux internals visibles.
3. **Visibility tightening** : mass-tool peut casser doctests. Vérifier `cargo doc --no-deps`.
4. **Reclasser optimization/** : faire dans PR isolée avec re-exports temporaires.
5. **Phase 5 refactors** : God-structs consommés à beaucoup d'endroits. Plusieurs étapes (field-by-field).

### E. Métriques d'avant/après

| Métrique | Avant | Après P1-3 | Après P4-6 |
|----------|------:|----------:|-----------:|
| Fichiers prod > 400 LOC | 41 | 25 | 15 |
| Fichiers prod > 30 % tests inline | 8 | 0 | 0 |
| `pub` items dans `hir_builder` | ~250 | ~250 | ~95 |
| `#[allow(dead_code)]` | 6 | 0 | 0 |
| `format!()` multi-line aux diag | 4 | 0 | 0 |
| Magic numbers hors `axle_common::limits` | 9 | 0 | 0 |
| God-structs identifiés | 2 | 2 | 0 |
| Builders/helpers factorisés | 0 | 0 | 6 |

### F. Cross-references avec autres audits

| Item ARCHI | Cross-référence |
|------------|-----------------|
| C-01 split program.rs | aucun |
| C-02 split visitor.rs | aucun |
| C-03 split escape/arena.rs | aucun |
| F-03 MAX_INHERITANCE_DEPTH | NAMING 4.1 (verdict cross-check) |
| H-01 156 pub→pub(crate) | NAMING E.5 (esquivé) |
| H-02 6 dead_code | NAMING E.1 |
| J-01 axle_codegen lib.rs tests inline | TESTS E.3 |
| G-01 MergeAlloca builder | DRY D1 (rejeté car phi recommended) |
| G-02 Diamond builder | DRY D2 |
| G-03 ClassLowerCtx | DRY (pas explicite, déduit) |
| I-02 stamps prêts non-câblés | LLVM B-4 (memory typed), F.1 (musttail) |

**Conclusion** : l'architecture macro d'Axle est saine. La dette technique est concentrée et mesurable. Le plan Phase 1-3 (~25 jours) traite 80 % des items à risque faible. Les phases 4-6 sont du refactor profond mais bien cernés.

---

## 11. Blueprints historiques — `AXLE_HIR_AUDIT_REPORT.md`

> Cette section consolide le contenu encore-pertinent de l'ancien audit HIR (réalisé pré-refonte V2/V4/V5). La majorité des chantiers §1-§14 originaux sont **landed** dans `git log`. Préservés ici à titre de référence vivante :
> - **§11.1** : call-tree exhaustif sema + codegen (utile pour comprendre l'arbre d'appel courant).
> - **§11.2** : règles à imposer (Annexe A) — toujours en vigueur.
> - **§11.3** : invariants compilateurs à formaliser, tests à préserver (§15).
> - **§11.4** : contrat sema → codegen (table de champs HIR cibles).
> - **§11.5** : blueprint architecture cible `hir_codegen` et `hir_builder` (§9, §10).
> - **§11.6** : mapping "avant → après" (Annexe B) pour reviewers.

### 11.1 Call-tree exhaustif sema + codegen

> **Formalisme.** Indentation = profondeur d'appel. `→` = appel direct. `?` = conditionnel. `*` = boucle. `‖` = parallèle/disjoint. `[I]` = invariant à respecter. `[F]` = condition d'échec.

#### 11.1.1 Sema — `analyze_with_opts(ast, opts)`

```
analyze_with_opts(ast, opts)
└─ build_hir_with_opts(ast, opts)
   └─ pipeline_orchestration::build(ast, ctx)
      │
      ├─ Phase 0 — synthèse stdlib
      │  ├─ synthesis::prelude(ctx)
      │  │  └─ * for free_fn in stdlib_meta.prelude.free_functions
      │  │     └─ stdlib_class::synthesize(ctx, name, span)
      │  │        ├─ ? if class-shaped → register_synthetic_class(...)
      │  │        ├─ ? if free-fn-shaped → register_synthetic_free_function(...)
      │  │        └─ ? if native-fn → register_native_fn(...)
      │  └─ synthesis::imports(ctx, ast)
      │     └─ * for use_decl in ast.declarations
      │        ├─ util::use_tree::collect_bindings(tree, &mut bindings)
      │        └─ * for (alias, original) in bindings
      │           └─ stdlib_class::synthesize(ctx, original, span)
      │
      ├─ Phase 1 — preregister
      │  ├─ passes::preregister_ids(ctx, ast)         [I1]
      │  ├─ passes::preregister_signatures(ctx, ast)  [I2]
      │  └─ passes::lower_declarations(ctx, ast)      [I3]
      │
      ├─ ── BARRIÈRE : ctx.naming.ids.freeze() ──     [I4]
      ├─ ── BARRIÈRE : ctx.program.next_node_id = ctx.next_hir_node_id() ── [I5]
      │
      ├─ Phase 2 — checks structurels avant transforms
      │  └─ checks::unsupported_features::run(program, errors)
      │     └─ HirVisit walks program
      │        ├─ ? HirExprKind::Lambda          → E0700 + span
      │        ├─ ? HirExprKind::AsyncBlock      → E0701 + span
      │        ├─ ? HirCallTarget::Import        → E0702 + span
      │        ├─ ? HirStmtKind::TryResources    → E0703 + span
      │        ├─ ? HirStmtKind::Unset           → E0704 + span
      │        └─ ? HirStmtKind::NestedItem(Type)→ E0705 + span
      │
      ├─ Phase 3 — transforms pre-check
      │  └─ transforms::pipeline::run_pre_check(program, cfg)
      │     ├─ ? cfg.const_fold       → const_fold::fold_program(program)
      │     ├─ ? cfg.peephole         → peephole::run(program)
      │     │                            (inclut rewrite srem_abs → Builtin(Abs))
      │     ├─ ? cfg.array_idioms     → array_idioms::run(program)
      │     │                            (rewrite for-of memset → ArrayFill,
      │     │                                          memcpy → ArrayCopy)
      │     └─ ? cfg.escape_promote   → escape::promote_stack_allocations(program)
      │
      ├─ Phase 4 — checks bloquants
      │  ├─ checks::ownership::check(program, errors)
      │  │  ├─ mutate::check(program, errors)             → E0281
      │  │  └─ flow::check(program, errors)
      │  │     └─ * for fn in program.functions
      │  │        └─ flow::check_function(fn, errors)
      │  │           └─ fixpoint(max 8 iters) over BindingKey states
      │  │              → E0501 / E0504 / E0505 / E0506 / E0508 / E0509
      │  ├─ checks::exception_check::check                → E0005
      │  ├─ checks::flow::check (break_continue/bool_condition/bare_return/reachable_return)
      │  ├─ checks::return_type::check                    → E0001
      │  ├─ checks::range_check::check                    → E0517
      │  └─ checks::double_await::check                   → E0510
      │
      ├─ Phase 5 — transforms post-check
      │  └─ transforms::pipeline::run_post_check(program, cfg)
      │     ├─ ? cfg.inline_trivial   → inline_trivial::run(program)
      │     ├─ ? cfg.strength_reduce  → strength_reduce::run(program)
      │     ├─ ? cfg.dce              → dce::run(program)
      │     └─ ? cfg.slot_class       → slot_class::run(program)
      │
      ├─ Phase 6 — analyses descriptives
      │  ├─ analysis::may_throw::compute   → HirFunction.may_throw + program.may_throw
      │  ├─ analysis::tail_call::compute   → program.tail_call_sites
      │  ├─ analysis::purity::run          → program.purity
      │  ├─ analysis::termination::run     → program.termination
      │  ├─ analysis::arena_usage::compute → HirFunction.uses_arena
      │  ├─ analysis::ctor_init::run       → HirFunction.ctor_inits_all
      │  ├─ analysis::loop_shape::run      → HirForOfStmt.has_outer_continue, etc.
      │  └─ analysis::main_signature::run  → HirFunction.effective_return_type
      │
      ├─ Phase 7 — bounds
      │  ├─ bounds::infer::infer_program(program)
      │  └─ bounds::propagate::propagate_program(program)
      │
      └─ Phase 8 — sortie
         ├─ #[cfg(debug_assertions)] program.assert_well_formed()
         ├─ #[cfg(debug_assertions)] program.validate_references()
         ├─ ? errors.is_empty() → Ok(program)
         └─ ? else              → Err(sort_errors(errors))
```

**Invariants.**
- **[I1]** Après preregister_ids : pour toute déclaration top-level, son `name → id` est dans `naming.ids` ; `program.functions` / `program.types` ont des stubs aux indices correspondants.
- **[I2]** Après preregister_signatures : tout `FunctionId` enregistré a une entrée dans `naming.sigs.fn_return_types`.
- **[I3]** Après lower_declarations : tout stub a été remplacé par un `HirFunction` ou `HirTypeDef` complet ; `current_locals` drainé ; `program.next_node_id` reflète tous les ids alloués.
- **[I4]** Après freeze : aucun `IdTable::insert_*` ne peut plus réussir. Les passes 2-8 ne touchent plus aux noms.
- **[I5]** `program.next_node_id` ≥ tous les `HirNodeId.0` existants.

**Conditions d'échec.**
- **[F1]** Une variante de `DeclarationKind` ou de `HirExprKind` / `HirStmtKind` ajoutée sans MAJ d'un visiteur : compile error.
- **[F2]** Une `IdTable` mutée après freeze : panic (assert).
- **[F3]** `assert_well_formed` ou `validate_references` qui échoue : panic en debug.
- **[F4]** Un check sema qui émet une erreur : push dans `errors`, jamais d'abort.

#### 11.1.2 Codegen — `compile_hir_to_module(hir, ctx, name)`

```
compile_hir_to_module(hir, ctx, name)
└─ compile_hir_to_module_with_meta(hir, ctx, name, meta)
   └─ ProgramCg::new(ctx, name, meta, hir)
      ├─ Target::initialize_native(InitializationConfig::default())  [F1]
      ├─ ctx.create_module(name)
      ├─ module.set_triple(default_triple)
      ├─ ctx.create_builder()
      ├─ HirTypeMapper::new(ctx).set_stdlib_handle_classes(...)
      └─ → ProgramCg { mcg: ModuleCg{...}, hir, indices: empty, meta, state: empty }
   │
   ▼
   pipeline::compile(cg, hir)
   │
   ├─ Pass 1 — pipeline::decl_types::run(cg, hir)
   │  └─ * for (name, def) in hir.types (topo order)
   │     ├─ ? Struct → ctx.opaque_struct_type("T.{name}").set_body(fields)
   │     ├─ ? Class  → idem + RTTI tag i32 trailing slot
   │     ├─ ? Enum   → discriminant-backed struct
   │     ├─ ? TypeAlias → no LLVM declaration
   │     └─ ? Interface → no LLVM declaration (vtable later)
   │
   ├─ Pass 2 — pipeline::declare_fns::run(cg, hir)
   │  └─ * for f in hir.functions
   │     └─ functions::declare(cg, f)                        [F2]
   │        ├─ effective_ret = f.effective_return_type     // ← lit le champ HIR
   │        ├─ fn_ty = type_mapper.function_type(...)
   │        ├─ llvm_fn = module.add_function(f.name, fn_ty)
   │        ├─ inline_hint::apply_if_trivial(...)
   │        ├─ fn_attrs::apply(...) / param_attrs / nullness / aliasing
   │        ├─ apply_nounwind_if_pure         // f.may_throw
   │        ├─ apply_purity_attrs              // hir.purity[f.id]
   │        └─ mcg.declare_function(llvm_fn)  // assert !frozen
   │
   ├─ ── BARRIÈRE : indices = TypeIndices::compute(hir) ──
   ├─ ── BARRIÈRE : mcg.freeze_functions() ──               [I-frozen]
   │
   └─ Pass 3 — pipeline::emit_bodies::run(cg, hir)
      └─ * for (i, f) in hir.functions
         ├─ ? f.is_native → continue
         └─ functions::emit_body(cg, i, f)                   [F3]
            ├─ entry_bb = ctx.append_basic_block(llvm_fn, LL_ENTRY_BB)
            ├─ builder.position_at_end(entry_bb)
            ├─ EmitFnCtx::new(cg)                            // RAII reset
            ├─ cg.state.bindings.entry_block = Some(entry_bb)
            ├─ cg.state.bindings.current_this  = f.kind.self_param().map(|p| p.0)
            ├─ cg.state.bindings.current_class = f.kind.class().map(|t| t.0)
            ├─ functions::bind_params(cg, llvm_fn, f)
            ├─ cg.state.scopes.defer_stack.push(Vec::new())
            ├─ stmt::dispatcher::lower_block_or_tail(cg, f)
            ├─ ? !cg.current_block_is_terminated()
            │  └─ functions::return_policy::emit_default_return(cg, f, &eff_ret)
            ├─ cg.state.scopes.defer_stack.pop()
            └─ EmitFnCtx::drop  → bindings.reset + caches.reset + scopes.reset
```

**Dispatch stmt** : `Return / Expression / VariableDecl / If / While / DoWhile / ForLoop / ForOf‖ForIn / Switch / Break / Continue / Block / Throw / Free / TryCatch / Synchronized / Defer / SuperCall / NestedItem(Function) / TryResources‖Unset‖NestedItem(Type) (internal_err LEAKED_PAST_SEMA) / Error (internal_err)`.

**Dispatch expr** : groupes `Literals / Bindings / Arith / Calls / Assignment / Control / Casts / Aggregates / Memory / Refcount / Range/String / Async / RTTI / Lambda (internal_err) / Error`. ForOf+ForIn factorisés via `lower_for_iter(pattern, iterable, body, hint)`.

**Invariants codegen.**
- **[I-frozen]** À l'entrée de pass 3, `mcg.functions` est figé.
- **[I-exhaustive]** `dispatch_expr` et `dispatch_stmt` sont exhaustifs sans `_ =>`.
- **[I-labels]** Tous les noms BB / valeurs LLVM viennent de `labels.rs`.
- **[I-abi]** Tous les symboles runtime FFI viennent de `axle_common::abi::symbol::*`.

**Conditions d'échec.**
- **[F1]** `Target::initialize_native` échoue → `internal_err(LLVM_NATIVE_TARGET_INIT)`.
- **[F2]** `decl_types` ou `declare_fns` échoue → erreur accumulée, pass 3 skip.
- **[F3]** `emit_body` échoue → erreur accumulée, on continue avec les fns suivantes.
- **[F4]** Variante HIR `Lambda`, `AsyncBlock`, `Import`, `Global`, `TryResources`, `Unset`, `NestedItem(Type)` rencontrée : `internal_err` (sema *aurait dû* filtrer).
- **[F5]** Tout `assert_per_function_state_clean` qui détecte un leak → debug_assert.

### 11.2 Règles à imposer (ex-Annexe A)

| Règle                                                                 | Stratégie de mise en œuvre                                          |
| --------------------------------------------------------------------- | ------------------------------------------------------------------- |
| **Codegen ne fait pas d'analyse HIR.**                                 | `tools/check_no_hir_visit_in_codegen.sh`                            |
| **Toute feature non implémentée = erreur sema avec span.**             | `tools/check_unsupported_in_codegen.sh` (whitelist transitoire)     |
| **Tous les labels LLVM viennent de `labels.rs`.**                      | `tools/check_no_inline_ll_label.sh`                                 |
| **Tous les symboles ABI viennent de `axle_common::abi`.**              | `tools/check_no_inline_abi_symbol.sh`                               |
| **Tout message d'erreur sema vient de `error/msg/*.rs`.**              | `tools/check_no_format_in_diag.sh` (étendu)                         |
| **`IdTable` figé après preregister.**                                  | `assert_unfrozen` runtime (en place)                                 |
| **`mcg.functions` figé après pass 2.**                                 | `assert!(!self.functions_frozen)` runtime (en place)                 |
| **Pas de `format!("{:?}", ty)` dans un diag.**                         | `tools/check_no_debug_format_in_diag.sh` étendu                     |
| **Pas de `Span::dummy()` en prod.**                                    | `tools/check_no_dummy_span.sh` (en place)                            |
| **Tout `HirFunctionKind::Method/Constructor/Destructor` a son `self_param`.** | `assert_well_formed`                                          |
| **Tout fichier du compilo < 450 lignes hors tests.**                   | `tools/check_file_lengths.sh` (NOUVEAU)                              |

### 11.3 Invariants & tests à préserver

#### Tests à conserver intacts
- **Sema.** Tous les `#[cfg(test)] mod tests` dans `hir_builder/` (~30 fichiers, ~120 tests).
- **Codegen.** Tests discriminants : `arena_using_function_emits_axle_arena_reset_before_return`, `arena_free_function_does_not_emit_arena_reset`, `main_returning_42_produces_valid_ir`, `param_passthrough_compiles`, `void_function_returns_void`, `empty_main_compiles_and_verifies`, `i32_returning_function_emits_ret_zero`.
- **Codegen — assignment / mem / ops / stmt / match** (~60 tests). À conserver.
- **`tests/samples/`** — programmes Axle entiers (régression bout-en-bout).

#### Tests négatifs (programmes qui doivent `result.is_failed()`)
Codes E0001-E0008, E0009, E0013-E0019, E0021, E0281-E0282, E0290, E0293-E0295, E0501/E0504/E0505/E0506/E0508, E0509, E0510. Tout test qui vérifie un code donné doit continuer à le produire.

#### Précautions par lot

| Lot                                 | Risque de régression                                                          | Mitigation                                                                |
| ----------------------------------- | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| 1 (bugs structurels)                | Destructeurs deviennent fonctionnels — code Axle qui s'appuyait sur leur no-op silencieux pourrait panic | Aucun sample ne dépend du non-fonctionnement des destructeurs ; vérifier par recherche `~`/`__dtor` dans `tests/samples/`. |
| 4-5 (analyses pré-calculées)        | Si le calcul sema diverge du calcul codegen retiré, fns arena-less émettent quand même `arena_reset` (ou inverse) | Pendant la transition, faire tourner les deux calculs en debug et `assert_eq!` |
| 6 (peephole srem_abs migré)         | La forme `let v = e % c; if v < 0 v = -v;` doit toujours produire `@llvm.abs.iN` | Tests existants vérifient l'IR. Nouveau test : même forme avec `else` doit NE PAS être rewrite. |
| 7 (array idioms)                    | Programmes qui émettaient `memset`/`memcpy` ne doivent pas perdre cette opt | Tests existants. Bonus : test pour `dst[i] = src[i]` cross-array. |
| 8 (Unsupported → sema)              | Code Axle utilisant lambda/async block était accepté sema mais rejeté codegen ; désormais rejeté plus tôt | Recoder tests qui validaient `result.is_err()` au niveau codegen pour valider au niveau sema avec le bon code E0700-E0705 |

#### Invariants compilateurs **à formaliser** dans des asserts

Pour empêcher la régression, ajouter en debug (via `assert_well_formed()` / `validate_references()`) :

1. **Tous les `HirFunctionKind::Method/Constructor/Destructor` ont `self_param.0 < params.len()`.**
2. **Tous les `HirFunction::is_native = true` ont `body.stmts.is_empty()` et `body.result.is_none()`.**
3. **Aucun `HirExprKind::Lambda` / `AsyncBlock` / `Global` / `Error` ne reste dans le HIR retourné** (après `checks::unsupported_features::run`).
4. **`program.may_throw_for(fid)` cohérent avec `program.functions[fid].may_throw`** — single source of truth.
5. **Tout `HirNodeId` < `program.next_node_id`.**
6. **Tout `LocalId` / `ParamId` référencé dans `HirExpr` est dans `HirFunction::locals` / `HirFunction::params`.**
7. **Toute `TypeId` référencée existe dans `program.types`** (déjà couvert par `validate_references`).

#### CI à durcir

```bash
tools/check_layers.sh                            # déjà existant
tools/check_no_debug_format_in_diag.sh           # déjà existant — étendu
tools/check_no_dummy_span.sh                     # déjà existant
tools/check_no_inline_ll_label.sh                # NOUVEAU
tools/check_no_hir_visit_in_codegen.sh           # NOUVEAU
tools/check_unsupported_in_codegen.sh            # NOUVEAU (whitelist)
tools/check_no_format_in_diag.sh                 # NOUVEAU
```

### 11.4 Contrat sema → codegen — table des champs HIR cibles

> **Règle.** Toute info dont codegen a besoin au-delà de la transcription pure doit être un **champ** sur le HIR. Codegen lit, ne recalcule jamais.

| Donnée                                  | Champ HIR                                   | Producteur sema                         |
| --------------------------------------- | ------------------------------------------- | --------------------------------------- |
| Function may throw                      | `HirFunction::may_throw: bool`              | `analysis::may_throw::compute`          |
| Function purity                         | `HirProgram::purity: HashMap<FnId, PurityInfo>` | `analysis::purity::run`             |
| Function termination                    | `HirProgram::termination: HashMap<FnId, …>` | `analysis::termination::run`            |
| Tail call sites                         | `HirProgram::tail_call_sites: HashSet<NodeId>` | `analysis::tail_call::compute`       |
| Function uses arena (NOUVEAU)           | `HirFunction::uses_arena: bool`             | `analysis::arena_usage::compute`        |
| Ctor initializes all fields (NOUVEAU)   | `HirFunction::ctor_inits_all: bool`         | `analysis::ctor_init::run`              |
| For-loop has outer continue (NOUVEAU)   | `HirForOfStmt::has_outer_continue: bool`    | `analysis::loop_shape::run`             |
| For-loop is a memset/memcpy idiom       | Variantes HIR `ArrayFill`/`ArrayCopy`       | `transforms::array_idioms::run`         |
| Local/param storage class               | `HirLocal::slot_class`, `HirParameter::slot_class` | `transforms::slot_class::run`    |
| Stack vs heap allocation                | `HirExprKind::HeapAlloc` vs `StackAlloc`    | `transforms::escape::promote_*`         |
| Effective return type for `main`        | `HirFunction::effective_return_type` (NOUVEAU) | `analysis::main_signature::run`     |

### 11.5 Blueprint architecture cible (§9, §10 originaux)

#### 11.5.1 Arborescence cible `hir_codegen`

```
crates/axle_codegen/src/
├── lib.rs, compiler.rs, target.rs
├── error/{mod.rs, msg/{builtin, cast, exception, invariants, layout,
│         leaked_past_sema (NOUVEAU), linker, runtime}.rs}
├── labels.rs                    (TOUTES constantes LLVM + factories)
├── abi_resolver.rs              (StdlibMetadata → symbol)
├── runtime/                     (FFI declarations — non hir_codegen)
├── binary/                      (object/linker — non hir_codegen)
└── hir_codegen/
    ├── mod.rs                   (≤ 50 L : pub mod * + une seule paire d'entry points)
    ├── ctx/
    │   ├── module_cg.rs           (ModuleCg : LLVM resources, write-once)
    │   ├── program_cg.rs          (ProgramCg : ModuleCg + hir + indices + stdlib_meta)
    │   ├── emit_state/            (split EmitState — cf. §11.5.3)
    │   │   ├── bindings.rs, scope_stacks.rs, block_caches.rs
    │   ├── emit_fn_ctx.rs         (RAII guard pour reset)
    │   ├── resolve.rs             (type_def, class_def, struct_def, fn_value, method)
    │   ├── runtime_attrs.rs       (purity attrs)
    │   └── llvm_helpers.rs        (zero_of, opaque_ptr_type, const_bool, current_function)
    ├── pipeline/                  (NOUVEAU — orchestration 3 passes)
    │   └── {mod, decl_types, declare_fns, emit_bodies}.rs
    ├── types.rs                   (HirTypeMapper)
    ├── functions/
    │   └── {declare, emit_body, bind_params, return_policy, arena_reset}.rs
    ├── stmt/                      (suppression alias dispatch_stmt)
    │   └── {dispatcher, return_stmt, if_stmt, switch_stmt, var_decl, break_continue}.rs
    ├── expr/                      (suppression alias dispatch_expr)
    │   ├── leaves/{literals, locals, string_literal}.rs
    │   ├── ops/{arith, cmp, bit, unary}.rs   (split ops/mod.rs)
    │   ├── control/{ternary, if_expr, block_expr, null_coalesce}.rs
    │   ├── match_expr/{scrutinee, arms, dispatch}.rs
    │   ├── {calls, casts, numeric, strings, logic, range_value, rtti, super_call}.rs
    │   └── stubs.rs               (À TERME : disparaît, sema rejette)
    ├── mem/{field, index, struct_init, malloc_array}.rs
    ├── aggregates/
    │   ├── array/{init, repeat, gep, bounds_check}.rs   (split array.rs)
    │   ├── {tuple, this_expr, scoped_path}.rs
    ├── alloc/
    │   └── {build (build_alloc+runtime_alloc), ctor (invoke_ctor+stamp_type_id),
    │        stack, refcount, free}.rs
    ├── loops/
    │   ├── range/{pattern, compare, induction, idiom_hook}.rs   (split range.rs)
    │   └── metadata.rs
    ├── concurrency/{spawn, spawn_args_layout, thunk, await_op}.rs
    ├── exceptions/{throw, try_catch, try_layout, dispatch, post_call_check, unwind}.rs
    ├── runtime/{call_builder, synchronized}.rs
    ├── assignment/{lvalue, assign, inc_dec}.rs
    ├── builtins/{print, system}.rs
    └── optimization/  (passes d'attributs LLVM)
```

#### 11.5.2 `mod.rs` cible (≤ 50 L)

```rust
//! HIR → LLVM lowering.

pub mod aggregates; pub mod alloc; pub mod assignment; pub mod builtins;
pub mod concurrency; pub mod exceptions; pub mod expr; pub mod functions;
pub mod loops; pub mod mem; pub mod ops; pub mod optimization;
pub mod runtime; pub mod stmt; pub mod types; pub mod ctx; pub mod pipeline;

pub(crate) mod array_storage; pub(crate) mod decl_types; pub(crate) mod exit;
pub(crate) mod simd; pub(crate) mod slot; pub(crate) mod spill; pub(crate) mod termination;

pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram, context: &'ctx Context, module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram, context: &'ctx Context, module_name: &str, meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = ctx::ProgramCg::new(context, module_name, meta.clone(), hir).map_err(|e| vec![e])?;
    pipeline::compile(&mut cg, hir)?;
    Ok(cg.into_module())
}
```

**Suppression** de tous les blocs « Phase J.x compat re-exports ».

#### 11.5.3 `EmitState` cible (3 sous-structs)

```
EmitState
├── bindings: BindingState<'ctx>           (← reset par EmitFnCtx::new)
│   ├── locals: HashMap<u32, LocalSlot>
│   ├── params: HashMap<u32, ParamSlot>
│   ├── local_slot_classes: HashMap<u32, SlotClass>
│   ├── current_this: Option<u32>
│   ├── current_class: Option<u32>
│   ├── current_fp_mode: FpMode
│   └── entry_block: Option<BasicBlock>
│
├── scopes: ScopeStacks<'ctx>               (← reset par EmitFnCtx::new)
│   ├── loop_stack: Vec<LoopContext>
│   ├── defer_stack: Vec<Vec<HirStmt>>
│   ├── try_catch_stack: Vec<TryScope>
│   └── cleanup_stack: Vec<Vec<Cleanup>>
│
└── caches: BlockCaches<'ctx>               (← reset à chaque changement de BB)
    ├── load_cache_block: Option<BasicBlock>
    ├── local_load_cache: HashMap<u32, BasicValueEnum>
    ├── heap_ptr_cache: HashMap<HeapPtrSlot, PointerValue>
    ├── gep_addr_cache: HashMap<…, PointerValue>
    ├── gep_value_cache: HashMap<…, BasicValueEnum>
    └── arith_cache: HashMap<ArithCacheKey, BasicValueEnum>
```

`function_uses_arena` disparaît (lecture directe de `f.uses_arena`). Invariant « rotation des caches sur changement de BB » dans `BlockCaches::rotate_for_new_block(current_bb)`. Invariant « les piles vides entre fonctions » dans `ScopeStacks::assert_clean()`. Invariant « locals/params réinitialisés » dans `BindingState::reset()`.

#### 11.5.4 `EmitFnCtx` RAII

```
┌─ EmitFnCtx::new(cg) ─────────────────────────────┐
│   pre-check: cg.state.scopes.assert_clean()       │
│   reset:     cg.state.bindings.reset()            │
│              cg.state.caches.reset()              │
│              cg.state.scopes.reset()              │
└──────────────────┬────────────────────────────────┘
                   │ emit_body lower stmts
┌─ EmitFnCtx::drop ─────────────────────────────────┐
│   reset:     bindings + caches + scopes           │
│   (NO assert — drop must not panic on unwind)     │
└───────────────────────────────────────────────────┘
```

#### 11.5.5 Arborescence cible `hir_builder` (sema)

> L'architecture sema est mieux structurée que codegen ; corrections marginales (nettoyage `mod.rs`, extractions > 350 L, complétion `save_function_state`).

```
crates/axle_sema/src/
├── lib.rs, assignability.rs, pretty.rs, span_index.rs
├── error/
│   ├── {mod, code, diag, factories (NOUVEAU)}.rs
│   └── msg/{access, arith, bounds, concurrency,
│            duplicates (NOUVEAU), exception, flow, internal, name,
│            ownership, pattern, range (NOUVEAU), ternary (NOUVEAU),
│            types, unsupported (NOUVEAU — E0700-E0705)}.rs
└── hir_builder/
    ├── mod.rs                        (≤ 80 L)
    ├── synthesis.rs                  (NOUVEAU — prelude + imports)
    ├── pipeline_orchestration.rs     (NOUVEAU — sort_errors + enchaînement)
    ├── options.rs                    (AnalyzeOptions)
    ├── ctx/
    │   ├── lower_ctx.rs              (LowerCtx réduit — per-prog only)
    │   ├── snapshot.rs               (FunctionSnapshot CORRIGÉ — +bounds_scope +null_scope)
    │   └── callable.rs
    ├── declaration_visitor.rs, tables.rs, scope.rs
    ├── int_eval/, null_propagate.rs, null_scope.rs
    ├── bounds/{infer, propagate}.rs
    ├── types/, type_def/{struct_decl, class_decl, interface_decl, enum_decl, alias}.rs
    ├── stdlib_class/{free_function, native_fn, type_ref}.rs
    ├── util/{root_binding, use_tree (NOUVEAU)}.rs
    ├── function/{builder (KindTemplate AVEC Destructor), lower_param}.rs
    ├── passes/{lower_decls, preregister_ids, preregister_signatures}.rs
    ├── transforms/
    │   ├── pipeline.rs               (PipelineConfig + run_*)
    │   ├── const_fold.rs, peephole.rs (étendu — pattern srem_abs)
    │   ├── strength_reduce.rs, dce.rs
    │   ├── escape/{collector, promoter}.rs
    │   ├── inline_trivial.rs
    │   ├── array_idioms.rs           (NOUVEAU — for-of → ArrayFill/ArrayCopy)
    │   └── slot_class/{locals, params, escape_taint}.rs
    ├── analysis/
    │   ├── may_throw.rs, purity.rs, tail_call.rs, termination.rs
    │   ├── arena_usage.rs            (NOUVEAU)
    │   ├── ctor_init.rs              (NOUVEAU)
    │   ├── loop_shape.rs             (NOUVEAU)
    │   └── main_signature.rs         (NOUVEAU)
    ├── checks/
    │   ├── exception_check.rs
    │   ├── ownership/{mutate, flow/{walk/{expr, lvalue, stmt}, state, tracker, diagnostics}}.rs
    │   ├── flow/{bare_return, bool_condition, break_continue, reachable_return}.rs
    │   ├── range_check.rs, return_type.rs, double_await.rs
    │   └── unsupported_features.rs   (NOUVEAU)
    ├── stmt/
    │   ├── block, exceptions, if_stmt
    │   ├── loops/{for_loop, for_of, while_stmt, do_while}.rs
    │   ├── misc, return_stmt, switch, var_decl
    └── expr/
        ├── access_grp/{access, lvalue, pointer_ops}.rs
        ├── assignment.rs
        ├── binary/{arith, bit, cmp, logic, range}.rs
        ├── coerce/{string_concat, type_ops, unary}.rs
        ├── ctrl/{lambda, match_expr/{arms, patterns, exhaustiveness}}.rs
        ├── dispatch/{calls, concurrency}.rs
        ├── leaves/{identifier, literals, scoped_path, this_expr}.rs
        └── mem/{allocation, collections}.rs
```

#### 11.5.6 `LowerCtx` split per-prog / per-fn

```rust
pub struct LowerCtx {
    // PER-PROGRAMME (jamais reset par begin_function)
    pub program: HirProgram,
    pub errors: Vec<SemanticError>,
    pub naming: NamingCache,
    pub stdlib_meta: StdlibMetadata,
    pub is_stdlib_module: bool,
    pub inline_trivial: bool,
    pub simd_capabilities: Option<SimdCapabilities>,
    pub(super) next_hir_node_id: u32,

    // PER-FONCTION (reset par begin_function, snapshot par save_function_state)
    pub fn_ctx: FunctionCtx,
}

pub struct FunctionCtx {
    pub scope: ScopeEnv,
    pub current_locals: Vec<HirLocal>,
    pub current_class: Option<TypeId>,
    pub current_self_param: Option<ParamId>,
    pub bounds_scope: BoundsScope,
    pub null_scope: NullScope,
    pub(super) next_local_id: u32,
    pub(super) next_param_id: u32,
}

impl FunctionCtx {
    pub fn fresh() -> Self { /* … */ }
    pub fn snapshot(&mut self) -> FunctionCtx { std::mem::replace(self, Self::fresh()) }
    pub fn restore(&mut self, snap: FunctionCtx) { *self = snap; }
}
```

`save_function_state` / `restore_function_state` deviennent triviaux et **impossibles à oublier d'étendre** : tout nouveau champ per-fonction est forcément ajouté à `FunctionCtx`.

### 11.6 Mapping "avant → après" (ex-Annexe B)

```
SEMA — hir_builder
───────────────────────────────────────────────────────────────
mod.rs (380 L)
  ├─ build_hir_with_opts ─────────────► pipeline_orchestration::build
  ├─ synthesize_prelude/imports ──────► synthesis::{prelude,imports}
  ├─ sort_errors ─────────────────────► pipeline_orchestration::sort_errors
  └─ AnalyzeOptions ──────────────────► options::AnalyzeOptions

ctx/lower_ctx.rs (368 L)
  ├─ champs per-prog ─────────────────► LowerCtx (réduit)
  └─ champs per-fn ───────────────────► LowerCtx::fn_ctx: FunctionCtx (NOUVEAU)

function/builder.rs
  └─ KindTemplate::Destructor ────────► AJOUT (Lot 1)
function/mod.rs
  └─ convert_destructor ──────────────► .with_self + .pin_class + .with_kind
ctx/snapshot.rs
  └─ FunctionSnapshot ────────────────► + bounds_scope + null_scope
passes/mod.rs
  └─ collect_use_bindings ────────────► util/use_tree::collect_bindings

type_def.rs (438 L) ────────────────► type_def/{struct_decl,class_decl,interface_decl,enum_decl,alias}.rs
expr/ctrl/match_expr.rs (453 L) ────► expr/ctrl/match_expr/{mod,arms,patterns,exhaustiveness}.rs
checks/ownership/flow/walk.rs (424)─► .../walk/{mod,expr,lvalue,stmt}.rs
transforms/slot_class.rs (385 L) ───► transforms/slot_class/{mod,locals,params,escape_taint}.rs
stmt/loops.rs (380 L) ──────────────► stmt/loops/{mod,for_loop,for_of,while_stmt,do_while}.rs

NOUVEAUX modules :
  analysis/{arena_usage, ctor_init, loop_shape, main_signature}.rs
  transforms/array_idioms.rs
  checks/unsupported_features.rs
  error/msg/{duplicates, ternary, range, unsupported}.rs


CODEGEN — hir_codegen
───────────────────────────────────────────────────────────────
mod.rs (127 L) ─────────────────────► ≤ 50 L ; tous les blocs « Phase J.x » disparaissent

ctx/emit_state.rs (397 L) ──────────► ctx/emit_state/{mod,bindings,scope_stacks,block_caches}.rs
ctx/program_codegen.rs (359 L) ─────► ctx/{program_cg.rs, module_cg.rs} ; renommé ProgramCg

functions/arena_reset.rs
  └─ function_body_uses_arena ───────► SUPPRIMÉ (lit f.uses_arena)
functions/return_policy.rs
  └─ effective_return_type ──────────► lit f.effective_return_type
functions/emit_body.rs
  └─ current_this = params.first() ──► current_this = f.kind.self_param().map(...)

alloc/heap.rs (360 L)
  └─ ctor_initializes_all_fields ───► SUPPRIMÉ (lit f.ctor_inits_all)
  └─ build_alloc / runtime_alloc ───► alloc/build.rs
  └─ invoke_ctor / stamp_type_id ───► alloc/ctor.rs

loops/range.rs (427 L) ─────────────► loops/range/{mod,pattern,compare,induction,idiom_hook}.rs
  └─ body_contains_outer_continue ──► SUPPRIMÉ (lit s.has_outer_continue)
loops/idiom.rs (497 L) ─────────────► SUPPRIMÉ (transforms::array_idioms côté sema)

ops/srem_abs_peephole.rs (402 L) ───► SUPPRIMÉ (transforms::peephole étendu côté sema)
ops/mod.rs (371 L) ─────────────────► ops/{mod,arith,cmp,bit,unary}.rs
expr/control.rs (372 L) ────────────► expr/control/{mod,ternary,if_expr,block_expr,null_coalesce}.rs
expr/match_expr.rs (356 L) ─────────► expr/match_expr/{mod,scrutinee,arms,dispatch}.rs
aggregates/array.rs (427 L) ────────► aggregates/array/{mod,init,repeat,gep,bounds_check}.rs
stmt/dispatcher.rs
  └─ ForOf + ForIn doublon ─────────► lower_for_iter helper

expr/calls.rs
  └─ Lambda / Import → unsupported ─► → internal_err(LEAKED_PAST_SEMA)
stmt/dispatcher.rs
  └─ TryResources/Unset/Nested(Type)► → internal_err(LEAKED_PAST_SEMA)
expr/stubs.rs ──────────────────────► SUPPRIMÉ (vide après lot 8)

NOUVEAUX modules :
  pipeline/{mod, decl_types, declare_fns, emit_bodies}.rs
  ctx/emit_state/{bindings, scope_stacks, block_caches}.rs
  alloc/{build, ctor}.rs
  error/msg/leaked_past_sema.rs
```

### 11.7 Points NON traités volontairement (ex-Annexe C)

Pour rester dans le mandat *« on consolide l'existant, pas de feature »* :

- **Lambda lowering** (closures + capture). Reste `Unsupported` → remplacé par E0700 sema.
- **Async block** (au-delà de spawn/await déjà fonctionnels). E0701.
- **TryResources** / **Unset** / **NestedItem(Type)**. E0703/E0704/E0705.
- **Top-level globals** (`HirExprKind::Global`). Rejeté par sema.
- **Range value type** (`Range<T>` retournable comme valeur). Reste `Unsupported`, à promouvoir en E0706.
- **Iterator protocol** pour `for-of` non-Range. Aujourd'hui sema émet E0517 ; codegen `internal_err(LEAKED_PAST_SEMA)`.

### 11.8 Helpers/classes à introduire (récap)

#### Côté codegen

| Nom                                          | Emplacement                          | Rôle                                          |
| -------------------------------------------- | ------------------------------------ | --------------------------------------------- |
| `ProgramCg<'ctx, 'hir>`                      | `hir_codegen/ctx/program_cg.rs`      | Renommé de `ProgramCodegen`                  |
| `BindingState<'ctx>`                         | `ctx/emit_state/bindings.rs`         | locals + params + current_this/class/fp_mode + slot_classes + entry_block |
| `ScopeStacks<'ctx>`                          | `ctx/emit_state/scope_stacks.rs`     | loop_stack + defer_stack + try_catch_stack + cleanup_stack |
| `BlockCaches<'ctx>`                          | `ctx/emit_state/block_caches.rs`     | local_load_cache + heap_ptr_cache + gep_*_cache + arith_cache + load_cache_block |
| `ClassParts<'a>` / `StructParts<'a>`         | `ctx/resolve.rs`                     | View typée + accesseurs `cg.class_def(TypeId)` |
| `cg.append_bb(label)`                        | `ctx/llvm_helpers.rs`                | append_basic_block(current_function, label) en un appel |
| `cg.branch_if_live(target)`                  | `ctx/llvm_helpers.rs`                | si !is_terminated → unconditional branch + return true |
| `cg.zero_of_hir(&HirType)`                   | `ctx/llvm_helpers.rs`                | shortcut zero_of(map(ty))                     |
| `cg.call_user_fn(...)` / `_with_unwind_check`| `expr/calls.rs`                      | factorise lower_args + build_call (+ post-call check) |
| `HirAllocBuilder<'cg, ...>`                  | `alloc/build.rs`                     | clarification (kind, ty, args, labels)        |
| `ExitChain<'cg, ...>`                        | `ctx/cleanup_chain.rs`               | regroupe defers + cleanups + arena_reset      |
| `cg.lower_for_iter(...)`                     | `loops/range/mod.rs`                 | factorise ForOf + ForIn                       |

#### Côté sema

| Nom                                          | Emplacement                          | Rôle                                          |
| -------------------------------------------- | ------------------------------------ | --------------------------------------------- |
| `FunctionCtx`                                | `ctx/function_ctx.rs`                | regroupe per-fn state (scope, locals, class, self, bounds, null, counters) |
| `FunctionCtx::fresh/snapshot/restore`        | idem                                 | API save/restore garantie complète            |
| `KindTemplate::Destructor(TypeId)`           | `function/builder.rs`                | variant manquant, débloque `convert_destructor` |
| `lower_for_iter(ctx, pattern, iterable, body)` | `stmt/loops/for_iter.rs`           | factorise ForOf+ForIn côté sema               |
| `require_compatible_numeric(...)`            | `expr/binary/util.rs`                | numeric compat pour arith/bit/cmp_binary      |
| `trait BinaryLowerer`                        | `expr/binary/util.rs`                | abstraction commune arith/bit/cmp/logic/range |
| `ctx.with_typed_scope(kind, f)`              | `ctx/lower_ctx.rs`                   | élargit `with_scope` avec tag (Block/Loop/MatchArm) |
| `analysis::{arena_usage, ctor_init, loop_shape, main_signature}` | `analysis/*.rs`  | nouveaux modules                              |
| `transforms::array_idioms`                   | `transforms/array_idioms.rs`         | rewrite ForOf{memset/memcpy} → ArrayFill/ArrayCopy |
| `checks::unsupported_features`               | `checks/unsupported_features.rs`     | refuse Lambda/AsyncBlock/TryResources/Unset/NestedItem(Type)/Import |

#### Côté axle_hir (commun)

| Nom                                          | Rôle                                          |
| -------------------------------------------- | --------------------------------------------- |
| `HirFunction::uses_arena: bool`              | nouveau champ                                 |
| `HirFunction::ctor_inits_all: bool`          | nouveau (utile uniquement quand kind == Constructor) |
| `HirFunction::effective_return_type: HirType`| nouveau                                       |
| `HirForOfStmt::has_outer_continue: bool`     | nouveau                                       |
| `HirStmtKind::ArrayFill { dst, range, value }` | nouvelle variante                           |
| `HirStmtKind::ArrayCopy { dst, src, range }` | idem                                          |
| `BuiltinId::Abs`                             | nouveau builtin pour `@llvm.abs.iN` après peephole |
| `HirType::is_by_value_scalar(&self)`         | méthode de classification scalar/pointer-like |
| `naming::fallback_local_label/fallback_param_label/synthetic_arg_name` | helpers pour labels par défaut |

#### Côté axle_common

| Nom                                          | Rôle                                          |
| -------------------------------------------- | --------------------------------------------- |
| `FrozenVec<T>`                               | Vec append-only avec freeze() / assert_unfrozen(). Réutilisable par sema (IdTable) et codegen (ModuleCg::functions) |

### 11.9 Messages d'erreur centralisés (templates)

#### Codegen — `error/msg/leaked_past_sema.rs` (NOUVEAU)

```rust
//! Variantes HIR qui ne devraient jamais atteindre codegen dans une
//! compilation sema-clean. Tout `internal_err` ici signale un sema
//! bug (le contrat checks::unsupported_features::run a été violé).

pub const LAMBDA_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::Lambda reached codegen — sema's \
     checks::unsupported_features::run should have rejected it (E0700)";

pub const ASYNC_BLOCK_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::AsyncBlock reached codegen (E0701)";

pub const IMPORT_CALL_LEAKED_PAST_SEMA: &str =
    "HIR: HirCallTarget::Import reached codegen (E0702)";

pub const TRY_RESOURCES_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::TryResources reached codegen (E0703)";

pub const UNSET_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::Unset reached codegen (E0704)";

pub const NESTED_TYPE_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::NestedItem(Type) reached codegen (E0705)";

pub const TOP_LEVEL_GLOBAL_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::Global reached codegen — module-level globals \
     are not yet implemented and should be rejected by sema";

pub const FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA: &str =
    "HIR: ForOf/ForIn over non-Range iterable reached codegen — \
     sema's checks::range_check::check should have emitted E0517";

pub const HIR_EXPR_ERROR_REACHED_CODEGEN: &str =
    "HIR: HirExprKind::Error reached codegen — \
     sema must abort before codegen on errored programs";

pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
    "HIR: HirStmtKind::Error reached codegen";
```

#### Sema — `error/msg/{duplicates, unsupported, ternary, range}.rs` (NOUVEAUX)

```rust
// error/msg/duplicates.rs
pub fn dup_label_for_function(name: &str) -> String { format!("top-level fn `{}`", name) }
pub fn dup_label_for_struct(name: &str) -> String   { format!("struct `{}`", name) }
pub fn dup_label_for_class(name: &str) -> String    { format!("class `{}`", name) }
pub fn dup_label_for_method(class: &str, m: &str) -> String { format!("class method `{}::{}`", class, m) }
pub fn dup_label_for_ctor(class: &str) -> String    { format!("constructor `{}`", class) }
pub fn dup_label_for_dtor(class: &str) -> String    { format!("destructor `{}`", class) }
pub fn dup_label_for_impl_method(class: &str, m: &str) -> String { format!("impl-block method `{}::{}`", class, m) }
pub fn dup_label_for_interface(name: &str) -> String { format!("interface `{}`", name) }
pub fn dup_label_for_enum(name: &str) -> String     { format!("enum `{}`", name) }
pub fn dup_label_for_alias(name: &str) -> String    { format!("type alias `{}`", name) }

// error/msg/unsupported.rs
impl SemanticError {
    def_error!(unsupported_lambda() = E0700, "lambdas (closures) are not yet implemented");
    def_error!(unsupported_async_block() = E0701, "block-level `async {{ ... }}` expressions are not yet implemented");
    def_error!(unsupported_import_call(name: &str) = E0702, "call to unresolved import `{name}` — only stdlib imports are currently supported");
    def_error!(unsupported_try_resources() = E0703, "`try (resource) {{ ... }}` is not yet implemented");
    def_error!(unsupported_unset_stmt() = E0704, "`unset` is not yet implemented");
    def_error!(unsupported_nested_type() = E0705, "nested type declarations are not yet implemented");
}

// error/msg/ternary.rs
impl SemanticError {
    def_error!(ternary_cond_not_bool(found: &str) = E0001, "ternary condition must be `bool`, found `{found}`");
}

// error/msg/range.rs (extrait de expr/binary/range.rs)
impl SemanticError {
    def_error!(range_lhs_not_int(found: &str) = E0001, "range lower bound must be an integer, found `{found}`");
    def_error!(range_rhs_not_int(found: &str) = E0001, "range upper bound must be an integer, found `{found}`");
    def_error!(range_bound_type_mismatch(lhs: &str, rhs: &str) = E0001, "range bounds must have the same type, found `{lhs}` and `{rhs}`");
}

// error/code.rs
pub enum ErrorCode {
    // … existant …
    E0700, E0701, E0702, E0703, E0704, E0705,
}
```

#### Constantes de naming HIR

```rust
// axle_hir::naming
pub fn fallback_local_label(id: u32) -> String { format!("local#{}", id) }
pub fn fallback_param_label(id: u32) -> String { format!("param#{}", id) }
pub fn synthetic_arg_name(idx: usize) -> String { format!("arg{}", idx) }
pub const LL_USER_STRUCT_PREFIX: &str = "T.";
pub fn ll_user_struct_name(name: &str) -> String { format!("{}{}", LL_USER_STRUCT_PREFIX, name) }
```

### 11.10 Statut des lots de migration

| Lot | Sujet | Statut |
|-----|-------|--------|
| 1 | Bugs structurels | done (commit 7cdb081) |
| 2 | Centralisation messages d'erreur sema | done (`error/msg/*.rs` + `tools/check_no_format_in_diag.sh`) |
| 3 | Centralisation messages codegen | done (`axle_codegen::error::msg::*`) |
| 4 | Centralisation labels LLVM | done (`axle_codegen::labels::*`) |
| 5 | Centralisation symboles ABI | done (`axle_common::abi::*`) |
| 6 | Split files >400 LoC | majorité done ; reste `LowerCtx` + `EmitState` (cf. `remaining.md` §10.3) |
| 7 | Invariants cross-pass | 9 tests landed dans `crates/axle_sema/tests/invariants.rs` ; étendre |
| 8 | Unsupported feature rejection sema-side | ouvert — voir §11.9 templates |

---

## 12. Blueprints d'architecture refonte — `AXLE_AUDIT_OPTIMISATION_COMPLET.md`

> Cette section consolide les **visions architecturales cible** des crates sema + codegen issues du grand audit d'optimisation (3000+ L). Statut : document de référence / vision stratégique ; le plan d'exécution incrémental vit dans `.claude/roadmap/remaining.md`. Préservé ici pour :
> - **§12.1** : arborescence cible `axle_sema` (transforms massivement étendus, analyses informationnelles).
> - **§12.2** : arborescence cible `axle_codegen` (sous-dossier `optimization/` complet).
> - **§12.3** : `TransformPipeline` configurable côté sema (PipelineConfig + TransformsToggle).
> - **§12.4** : `OptimizationDriver` côté codegen + `OptLevel`/`MetadataFlags` étendus.
> - **§12.5** : table catalogue `RUNTIME_ATTRS`.
> - **§12.6** : algorithmes critiques (DCE, CSE, LICM, BCE, refcount elision, TCE, strength reduction).
> - **§12.7** : statut migration par phase + gains chiffrés cumulés.

### 12.1 Arborescence cible `axle_sema`

```
crates/axle_sema/src/
├── lib.rs                       (analyze_with_opts public API)
├── error/                       (inchangé)
├── pretty.rs                    (inchangé)
├── span_index.rs                (inchangé)
├── assignability/               ← split du fichier monolithique (633 L)
│   ├── mod.rs                   (façade : is_assignable)
│   ├── numeric.rs               (promotion numérique)
│   ├── pointer.rs               (HeapOwned ↔ Borrow ↔ HeapShared)
│   ├── nullable.rs              (Nullable<T> rules)
│   ├── array.rs                 (Array → Borrow<Array>, Array<T,N> → Array<T,Dynamic>)
│   ├── tuple.rs                 (tuple matching)
│   ├── class_walk.rs            (walk_class_base — héritage)
│   └── tests.rs
├── hir_builder/
│   ├── mod.rs                   (façade : build_hir_with_opts)
│   ├── pipeline.rs              ← NEW : OrchestrationPipeline configurable
│   ├── ctx/                     (LowerCtx — inchangé)
│   ├── declaration_visitor.rs, tables.rs, scope.rs, builtins.rs
│   ├── int_eval/
│   ├── null/                    ← regroupement (mod.rs + propagate.rs + scope.rs)
│   ├── stdlib_class/
│   ├── types/, type_def.rs      (à splitter)
│   ├── function/                (convert/builder/lower_param)
│   ├── expr/, stmt/
│   ├── passes/                  (PASS DE CONSTRUCTION — preregister_ids/sigs, lower_decls)
│   ├── checks/                  (DIAGNOSTICS)
│   ├── transforms/              ← MASSIVEMENT ÉTENDU
│   │   ├── mod.rs               (façade)
│   │   ├── pipeline.rs          ← NEW : TransformPipeline
│   │   ├── const_fold/{mod, int_eval, propagate}.rs
│   │   ├── escape/
│   │   ├── inline/              ← refonte : {trivial, size_based (NEW), cost_model (NEW)}
│   │   ├── slot_class.rs
│   │   ├── dce/                 ← NEW : {mod, liveness, eliminator, tests}.rs
│   │   ├── cse/                 ← NEW : {mod, value_numbering, dominator, eliminator}.rs
│   │   ├── licm/                ← NEW : {mod, invariant, safety, hoister}.rs
│   │   ├── strength_reduce/     ← NEW : {mod, int, float, induction}.rs
│   │   ├── peephole/            ← NEW : {mod, pattern, runner, patterns/{arith, cmp, logic, bit}}.rs
│   │   ├── tail_call_elim/      ← NEW : {mod, detector, rewriter}.rs
│   │   ├── refcount_elision/    ← NEW : {mod, lifetime, eliminator}.rs
│   │   ├── bounds_check_elim/   ← NEW : {mod, eliminator}.rs
│   │   ├── null_check_elim/     ← NEW : {mod, eliminator}.rs
│   │   ├── reassoc.rs           ← NEW : (a+1)+(b+1) → a+b+2
│   │   ├── const_propagate.rs   ← NEW : SCCP
│   │   └── tests/
│   ├── analysis/                ← MASSIVEMENT ÉTENDU
│   │   ├── may_throw.rs         (existant)
│   │   ├── purity.rs            ← NEW : memory(none/read/write)
│   │   ├── termination.rs       ← NEW : willreturn, mustprogress
│   │   ├── aliasing.rs          ← NEW : pour TBAA scoped
│   │   ├── escape_param.rs      ← NEW : pour nocapture
│   │   ├── param_mutation.rs    ← NEW : readonly/writeonly param
│   │   ├── devirtualize.rs      ← NEW : !callees pour méthodes
│   │   ├── loop_shape.rs        ← NEW : unroll hints
│   │   └── dominator/           ← NEW : utility commun CSE/LICM
│   │       └── {mod, tree, builder}.rs
│   └── bounds/{mod, infer, propagate}.rs
└── tests/
```

### 12.2 Arborescence cible `axle_codegen` (focus `optimization/`)

```
crates/axle_codegen/src/
├── lib.rs, compiler.rs, target.rs, error/, labels.rs, abi_resolver.rs
├── binary/, runtime/
└── hir_codegen/
    ├── mod.rs                   (façade : compile_hir_to_module)
    ├── pipeline.rs              ← NEW : 3-pass pipeline configurable
    ├── ctx/
    │   ├── module_cg.rs         ← split : ModuleCg seul
    │   ├── program_codegen.rs   ← split : ProgramCodegen seul
    │   └── {emit_state, emit_fn_ctx, cleanup_chain, cache_api, resolve, llvm_helpers}.rs
    ├── types.rs, decl_types.rs
    ├── functions/
    │   ├── declare.rs           ← extends pour appeler optimization::fn_attrs
    │   ├── bind_params.rs       ← extends pour appeler optimization::param_attrs
    │   └── {emit_body, return_policy, arena_reset}.rs
    ├── dispatch_expr.rs, dispatch_stmt.rs
    ├── expr/                    ← NEW : split éparpillé
    │   ├── arith/{mod, int, float (← attache fast-math), div_guard, cache}.rs
    │   ├── {cmp, bit, unary, logic, coerce, cast}.rs
    │   ├── peephole/{mod, srem_abs}.rs
    │   └── literals.rs
    ├── stmt/{mod, block, return_, if_, switch, var_decl, exit}.rs
    ├── mem/
    │   ├── field.rs             ← attache !tbaa, !range, !invariant.load
    │   ├── safe_field.rs        ← split de field.rs
    │   ├── index.rs             ← attache !tbaa, !range, !nontemporal
    │   ├── struct_init.rs, malloc_array.rs
    ├── allocation.rs, alloca.rs (← émet @llvm.lifetime.start), array_storage.rs
    ├── aggregates/, assignment/
    ├── calls/                   ← split de calls.rs
    │   ├── dispatch.rs
    │   ├── purity.rs
    │   ├── post_call_check.rs   ← attache !prof
    │   ├── tail_call.rs         ← NEW : détection + set_tail_call
    │   └── coalesce_polls.rs    ← NEW : fusion polls successifs
    ├── args.rs
    ├── loops/
    │   ├── range.rs, idiom.rs
    │   └── metadata.rs          ← extends : tous loop hints (3.1.20-3.1.27)
    ├── match_expr/              ← split
    │   ├── {mod, arm, jump_table (NEW : génération switch dense), binding}.rs
    ├── exceptions/{mod, throw, try_catch, try_layout, unwind, post_call_check, dispatch}.rs
    ├── concurrency/, builtins/
    ├── {strings, refcount, synchronized, rtti, super_call, runtime_call, stubs, slot, spill, termination}.rs
    │
    └── optimization/            ← NEW DIRECTORY entier
        ├── mod.rs               (façade : OptimizationDriver)
        ├── pipeline.rs          (séquencement attachements)
        ├── fn_attrs/            ← attributs au niveau fonction
        │   └── {mod, deriver, memory, lifetime, linkage, safety}.rs
        ├── param_attrs/         ← attributs au niveau paramètre
        │   └── {mod, deriver, nullness, aliasing, access, abi, safety}.rs
        ├── runtime_attrs/       ← table catalogue
        │   └── {mod, catalog, attacher}.rs
        ├── tbaa/                ← Type-Based Alias Analysis
        │   └── {mod, tree (TbaaTree<'ctx>), struct_layout, attacher}.rs
        ├── metadata/            ← metadata HIR-driven
        │   └── {mod, range_md, invariant_md, nonnull_md, align_md, annotation_md, nontemporal, attacher}.rs
        ├── branch_weights/      ← !prof
        │   └── {mod, profile (BranchProfile enum), catalog, attacher}.rs
        ├── fast_math/           ← FP flags
        │   └── {mod, flags (FpMode → FastMathFlags), attacher}.rs
        ├── lifetime/            ← @llvm.lifetime.start/end
        │   └── {mod, tracker, intrinsics}.rs
        ├── tail_call/           ← set_tail_call
        │   └── {mod, detector, attacher}.rs
        └── llvm_attrs/          ← UTILS génériques
            └── {mod, add_attr (centralise add_function_enum_attribute), kind_id (cache)}.rs
```

### 12.3 `TransformPipeline` configurable

```rust
// crates/axle_sema/src/hir_builder/pipeline.rs

pub struct PipelineConfig {
    pub opt_level: u8,
    pub transforms: TransformsToggle,
    pub diagnostics: DiagnosticToggle,
}

#[derive(Default)]
pub struct TransformsToggle {
    pub const_fold: bool,
    pub const_propagate: bool,
    pub escape_promote: bool,
    pub inline_trivial: bool,
    pub inline_size_based: bool,
    pub dce: bool,
    pub cse: bool,
    pub licm: bool,
    pub strength_reduce: bool,
    pub peephole: bool,
    pub tail_call_elim: bool,
    pub refcount_elision: bool,
    pub bounds_check_elim: bool,
    pub null_check_elim: bool,
    pub reassoc: bool,
    pub slot_class: bool,
}

impl TransformsToggle {
    pub fn for_opt_level(level: u8) -> Self {
        match level {
            0 => Self {
                // À -O0 on veut DÉJÀ battre C++ -O0 et matcher C++ -O1 sur certains cas.
                const_fold: true, const_propagate: true, escape_promote: true,
                inline_trivial: true, slot_class: true,
                dce: true, peephole: true, refcount_elision: true,
                bounds_check_elim: true, null_check_elim: true, strength_reduce: true,
                ..Self::default()
            },
            1 => Self { cse: true, licm: true, tail_call_elim: true,
                        inline_size_based: true, reassoc: true,
                        ..Self::for_opt_level(0) },
            2 | 3 => Self { ..Self::for_opt_level(1) },
            _ => Self::for_opt_level(3),
        }
    }
}

/// Ordre canonique des passes — chaque pass nourrit la suivante :
///   Phase A — Scalar simplifications : const_fold → const_propagate → peephole
///   Phase B — Allocation & inlining : escape_promote → inline_{trivial, size_based}
///   Phase C — Eliminations & restructuring : dce → strength_reduce → reassoc → cse → licm
///   Phase D — Analysis-driven elim : bounds_check_elim → null_check_elim → refcount_elision
///   Phase E — Control-flow : tail_call_elim
///   Phase F — Annotations finales : slot_class
pub fn run(program: &mut HirProgram, config: &PipelineConfig) {
    let t = &config.transforms;

    // A
    if t.const_fold        { transforms::const_fold::run(program); }
    if t.const_propagate   { transforms::const_propagate::run(program); }
    if t.peephole          { transforms::peephole::run(program); }
    // B
    if t.escape_promote    { transforms::escape::promote_stack_allocations(program); }
    if t.inline_trivial    { transforms::inline::trivial::run(program); }
    if t.inline_size_based { transforms::inline::size_based::run(program); }
    // C
    if t.dce               { transforms::dce::run(program); }
    if t.strength_reduce   { transforms::strength_reduce::run(program); }
    if t.reassoc           { transforms::reassoc::run(program); }
    if t.cse               { transforms::cse::run(program); }
    if t.licm              { transforms::licm::run(program); }
    // D
    if t.bounds_check_elim { transforms::bounds_check_elim::run(program); }
    if t.null_check_elim   { transforms::null_check_elim::run(program); }
    if t.refcount_elision  { transforms::refcount_elision::run(program); }
    // E
    if t.tail_call_elim    { transforms::tail_call_elim::run(program); }
    // F
    if t.slot_class        { transforms::slot_class::run(program); }

    // Analyses — toujours faites (informent codegen).
    analysis::may_throw::compute(program);
    analysis::purity::compute(program);
    analysis::termination::compute(program);
    analysis::aliasing::compute(program);
    analysis::escape_param::compute(program);
    analysis::param_mutation::compute(program);
    analysis::devirtualize::compute(program);
    analysis::loop_shape::compute(program);
}
```

### 12.4 `OptimizationDriver` côté codegen

```rust
// crates/axle_codegen/src/hir_codegen/optimization/mod.rs

/// Driver central qui orchestre tous les attachements d'attributs/metadata.
/// Une instance par fonction. Construit en `EmitFnCtx::new`, consulté par
/// chaque emit-helper (mem/field, mem/index, ops/float, calls/dispatch, …).
pub(crate) struct OptimizationDriver<'cg, 'ctx, 'hir> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    tbaa: &'cg tbaa::TbaaTree<'ctx>,             // pré-construit Pass 1.5
    lifetime: lifetime::LifetimeTracker<'ctx>,    // tracker scope-bounded allocas
    fp_mode: FpMode,                              // depuis HirFunction.fp_mode
}

impl<'cg, 'ctx, 'hir> OptimizationDriver<'cg, 'ctx, 'hir> {
    pub fn finish_load(&mut self, inst: InstructionValue<'ctx>, info: LoadInfo<'_>)
        -> Result<(), CodegenError>
    {
        self.tbaa.attach_load(inst, info.hir_ty);
        if let Some(range) = info.value_range() {
            metadata::range_md::attach(self.cg.context, inst, range);
        }
        if info.is_invariant { metadata::invariant_md::attach(self.cg.context, inst); }
        if info.is_nonnull_pointer() { metadata::nonnull_md::attach(self.cg.context, inst); }
        if let Some(size) = info.dereferenceable_size() {
            metadata::nonnull_md::attach_dereferenceable(self.cg.context, inst, size);
        }
        if let Some(align) = info.align() { metadata::align_md::attach(self.cg.context, inst, align); }
        Ok(())
    }

    pub fn finish_store(&mut self, inst: InstructionValue<'ctx>, info: StoreInfo<'_>)
        -> Result<(), CodegenError>
    {
        self.tbaa.attach_store(inst, info.hir_ty);
        if info.is_nontemporal { metadata::nontemporal::attach(self.cg.context, inst); }
        if let Some(align) = info.align() { metadata::align_md::attach(self.cg.context, inst, align); }
        Ok(())
    }

    pub fn finish_fp(&mut self, inst: InstructionValue<'ctx>) {
        fast_math::attacher::attach(inst, self.fp_mode);
    }

    pub fn finish_branch(&mut self, inst: InstructionValue<'ctx>, profile: BranchProfile)
        -> Result<(), CodegenError>
    {
        branch_weights::attacher::attach(self.cg.context, inst, profile)
    }

    pub fn finish_call(&mut self, site: CallSiteValue<'ctx>, info: CallInfo<'_>) {
        if info.is_tail_position { tail_call::attacher::attach_tail(site); }
        if info.is_cold          { tail_call::attacher::attach_cold(site); }
    }

    pub fn finish_function(&mut self) -> Result<(), CodegenError> {
        self.lifetime.emit_all_ends(self.cg)
    }
}

pub struct LoadInfo<'a> {
    pub hir_ty: &'a HirType,
    pub is_invariant: bool,
    pub source: LoadSource<'a>,
}

pub enum LoadSource<'a> {
    StructField { struct_ty: TypeId, field_index: u32 },
    ArrayElement { elem_ty: &'a HirType },
    HeapPtrPayload, LocalSlot, ParamSlot, GlobalConst,
}
```

#### `OptLevel` étendu (compiler.rs)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    #[default] O0, O1, O2, O3,
    Os, Oz,    // ← NEW : optimize for size
}

impl OptLevel {
    pub fn pass_pipeline_spec(self) -> &'static str {
        match self {
            Self::O0 => "",
            Self::O1 => "default<O1>", Self::O2 => "default<O2>", Self::O3 => "default<O3>",
            Self::Os => "default<Os>", Self::Oz => "default<Oz>",
        }
    }

    pub fn metadata_flags(self) -> MetadataFlags {
        match self {
            Self::O0 => MetadataFlags {
                tbaa: true,             // ← activé même -O0 (informe LLVM si LTO ensuite)
                range: true, invariant_load: true, nonnull: true,
                dereferenceable: true, align: true,
                branch_weights: false,  // pas crucial -O0
                fast_math: true, lifetime: true, tail_call: true,
                nontemporal: false,     // -O2+ only
                annotation: cfg!(debug_assertions),
            },
            _ => MetadataFlags::all_on(),
        }
    }
}

pub struct MetadataFlags {
    pub tbaa: bool, pub range: bool, pub invariant_load: bool,
    pub nonnull: bool, pub dereferenceable: bool, pub align: bool,
    pub branch_weights: bool, pub fast_math: bool, pub lifetime: bool,
    pub tail_call: bool, pub nontemporal: bool, pub annotation: bool,
}
```

### 12.5 Table catalogue `RUNTIME_ATTRS`

```rust
// crates/axle_codegen/src/hir_codegen/optimization/runtime_attrs/catalog.rs

use axle_common::abi::symbol;
use FunctionAttr::*; use ParamAttr::*; use ReturnAttr::*;

/// Une SEULE source de vérité, alimentée par les contrats du runtime.
pub(crate) static RUNTIME_ATTRS: &[(&str, RuntimeAttrs)] = &[
    // — Polling exception state —
    (symbol::HAS_EXCEPTION, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryRead], ret_attr: None, param_attrs: &[],
    }),
    (symbol::CURRENT_EXCEPTION, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryRead], ret_attr: None, param_attrs: &[],
    }),
    (symbol::TAKE_EXCEPTION, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryReadWrite, Cold], ret_attr: None, param_attrs: &[],
    }),
    (symbol::UNHANDLED_EXCEPTION, RuntimeAttrs {
        fn_attrs: &[Nounwind, Noreturn, Cold], ret_attr: None, param_attrs: &[],
    }),

    // — Allocators (libc) —
    (symbol::MALLOC, RuntimeAttrs {
        fn_attrs: &[Nounwind, AllocFamily("malloc"), AllocKind("alloc,uninitialized"), AllocSize(0)],
        ret_attr: Some(NoaliasReturn), param_attrs: &[],
    }),
    (symbol::CALLOC, RuntimeAttrs {
        fn_attrs: &[Nounwind, AllocFamily("malloc"), AllocKind("alloc,zeroed"), AllocSize(0,1)],
        ret_attr: Some(NoaliasReturn), param_attrs: &[],
    }),
    (symbol::FREE, RuntimeAttrs {
        fn_attrs: &[Nounwind, AllocFamily("malloc"), AllocKind("free")],
        ret_attr: None, param_attrs: &[(0, NoUndef), (0, AllocPtr)],
    }),

    // — Arena —
    (symbol::ARENA_ALLOC, RuntimeAttrs {
        fn_attrs: &[Nounwind, AllocFamily("axle_arena"), AllocKind("alloc,uninitialized"), MemoryInaccessibleMem],
        ret_attr: Some(NoaliasReturn), param_attrs: &[],
    }),
    (symbol::ARENA_RESET, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryInaccessibleMem], ret_attr: None, param_attrs: &[],
    }),

    // — Refcount —
    (symbol::SHARED_ALLOC, RuntimeAttrs {
        fn_attrs: &[Nounwind, AllocFamily("axle_shared"), AllocKind("alloc,zeroed"), AllocSize(0)],
        ret_attr: Some(NoaliasReturn), param_attrs: &[],
    }),
    (symbol::REFCOUNT_INCREMENT, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryArgmemReadWrite],
        ret_attr: None, param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),
    (symbol::REFCOUNT_DECREMENT, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryArgmemReadWrite],
        ret_attr: None, param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),

    // — Mutex —
    (symbol::MUTEX_LOCK, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryInaccessibleMem],
        ret_attr: None, param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),
    (symbol::MUTEX_UNLOCK, RuntimeAttrs {
        fn_attrs: &[Nounwind, MemoryInaccessibleMem],
        ret_attr: None, param_attrs: &[(0, NoUndef), (0, NonNull)],
    }),
    // ... etc pour tous les symboles
];

pub(crate) fn apply_for_symbol<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>, symbol: &str, fn_val: FunctionValue<'ctx>,
) {
    let Some((_, attrs)) = RUNTIME_ATTRS.iter().find(|(s, _)| *s == symbol) else { return; };
    for attr in attrs.fn_attrs { attacher::add_function_attr(cg.context, fn_val, *attr); }
    if let Some(ret) = attrs.ret_attr { attacher::add_return_attr(cg.context, fn_val, ret); }
    for (i, p) in attrs.param_attrs { attacher::add_param_attr(cg.context, fn_val, *i, *p); }
}
```

### 12.6 Algorithmes critiques (DCE / CSE / LICM / BCE / refcount elision / TCE / SR)

#### 12.6.1 DCE (Dead Code Elimination) — fixed-point sur liveness

```
1. Liveness analysis (HirVisit, backward dataflow)
   live_set : HashSet<LocalId | ParamId>
   Pour chaque function (à l'envers) :
     Pour chaque bloc à l'envers, pour chaque stmt à l'envers :
       match stmt :
         Return(e)         : add_uses(e)
         Assign(lv, e)     :
           if not_in_live_set(lv) and is_pure(e) : mark_for_removal  // dead store
           else : add_uses(e) ; add_uses(lv) (pour Field/Index targets)
         VariableDecl(d, e):
           if not_in_live_set(d) and is_pure(e) : mark_for_removal   // dead binding
           else : add_uses(e)
         Throw / Return / Call_with_side_effects : add_uses(operands)

2. Elimination (HirVisitMut) — bloc.stmts.retain(|s| !marked_for_removal(s))

3. Itérer jusqu'à fixpoint (≤ 5 iters en pratique).

Pure(e) check : pas de Call (sauf builtin pur listé), pas d'allocation,
pas de Throw, pas de Field/Index assign. Récursif sur opérandes.
```

#### 12.6.2 CSE (Common Subexpression Elimination) — dominator-aware

```
Pré-requis : DominatorTree sur le CFG dérivé du HIR-block-tree.

1. Construction CFG synthétique
   Chaque bloc HIR = un noeud BB. If/While/For/Switch créent des arêtes.

2. Construction arbre dominator (Lengauer-Tarjan O(E·α(V,E)))

3. Value Numbering
   key = canonical_form(expr) :
     - Tri opérandes pour ops commutatifs (Add, Mul, And, Or, Eq, Ne)
     - Hash récursif sur arbre normalisé
     - Inclusion HirType pour désambigüer

   Walk pre-order in dominator tree :
     For each expr in current block :
       key = canonical_form(expr)
       if let Some((canonical_id, canonical_bb)) = value_table.get(key) :
         if dominator_tree.dominates(canonical_bb, current_bb) :
           substitutions.insert(expr.node_id, canonical_id)
           continue
       value_table.insert(key, (expr.node_id, current_bb))

4. Elimination — create temp Local pour chaque canonical, replace.
```

#### 12.6.3 LICM (Loop-Invariant Code Motion)

```
Pour chaque function, pour chaque loop (While/For/DoWhile) :

1. Identifier le pre-header (insérer un Block parent si absent).

2. Identifier expressions invariantes :
   loop_modified : Set<LocalId | ParamId>
   For each expr inside loop body :
     skip if Local/Param ; skip si touche loop_modified ;
     skip si Call non-pure ; skip si allocation ;
     else : candidate

3. Vérifier sûreté de hoisting (pas d'exception déclenchable, pas de
   sémantique observable changée, bounds prouvés par BCE si index).

4. Émettre hoisting :
   fresh_id = program.next_local_id()
   pre_header.stmts.push(VariableDecl{ local: fresh_id, ty, init: Some(expr), Const });
   replace expr with Local(fresh_id) in loop body

5. Itérer jusqu'à fixpoint (rare 2e passe).
```

#### 12.6.4 Bounds Check Elimination

```
Pré-requis : `bounds::infer` produit IntRangeMap : HirNodeId → IntRange.

For each Index expr in HIR :
  let receiver = &expr.receiver ; let idx = &expr.idx
  let arr_len_range = match receiver.ty :
    Array { size: Static(n) } → IntRange::exact(n)
    Array { size: Dynamic } → propagate.lookup_array_len(receiver) ou unknown
    HeapOwned<Array<_>> → propagate.lookup_array_len(receiver)
    _ → IntRange::unknown()
  let idx_range = bounds::infer::infer_range(idx, &scope)
  if idx_range.lo >= 0 && idx_range.hi <= arr_len_range.lo :
    program.elided_bounds_checks.insert(expr.node_id)

Codegen consulte program.elided_bounds_checks et skip le check si présent.
```

#### 12.6.5 Refcount Elision — détecte pairs (Inc, Dec) inutiles

```
Pour chaque function body :
  1. Collecter pour chaque shared<T> binding son AliasGroup
     (Locals pointant vers la même allocation logique).
  2. Collecter sites RefcountInc/Dec liés à chaque Group.
  3. Pour chaque Group :
       if no_capture(group) and balanced_inc_dec(group) :
         mark all Inc/Dec ops in group as elided

  no_capture(group) :
    walk_function_body, return false si :
      - return contient Local du group
      - assign à Field/Index dont RHS est Local du group
      - call avec arg-Local du group dans position qui capture
      - spawn arg du group

  balanced_inc_dec(group) :
    Σ Inc == Σ Dec (RAII garantit en général).
```

#### 12.6.6 Tail Call Elimination (HIR-side)

```
For each self-recursive function f :
  1. tail_calls : walker avec flag "in_tail_position" :
     visit Return(Some(e)) where e == Call(f, args) : tail_calls.push(e.node_id)

  2. Si vide : skip.

  3. Wrapper body in infinite loop with break :
     Avant :
       fn f(p1, p2, ...) : R { if cond { return f(args); } ; return base_case; }
     Après :
       fn f(p1, p2, ...) : R {
         loop {
           // body avec :
           //   Return(Some(Call(f, args))) → p1=args[0]; p2=args[1]; continue;
           //   Return(Some(e)) autre       → break with value e;
         }
       }

  4. Codegen le `loop {}` comme BB avec back-edge.
```

#### 12.6.7 Strength Reduction (induction var)

```
Pattern :
  for (i in lo..hi) { use(i * N); }   // ou i+i+i, ou i<<k

Transformation :
  let _j = lo * N;
  for (i in lo..hi) { use(_j); _j = _j + N; }

Conditions :
  - i est induction var monotone (inc by const).
  - Expression linéaire en i (i*N, i+N, (i+a)*N, ...).
  - N compile-time constant.
```

### 12.7 Statut migration par phase + gains chiffrés

| Phase | Périmètre | Statut |
|-------|-----------|--------|
| 0 | Setup optimization arborescence, kind IDs centralisés | ✅ |
| 1 | `param_attrs`, `fast_math`, `runtime_attrs` catalog, `tail_call` attribute, `branch_weights` | ✅ |
| 2 | `tbaa` flat per-primitive, `range_md` (bool + RTTI tag), `invariant_md` (RTTI tag), `nonnull_md` (mem/field loads), `align_md` helper, `lifetime` function-scope | ✅ wire-up. Follow-ups : tbaa hiérarchique avec offsets struct, range_md pour `bounds::infer`, lexical-scope `lifetime.end`, vtable `invariant.load` (gated dispatch virtuel) |
| 3 | Passes HIR critiques | ⚠️ partial — `dce`, `peephole` (14 patterns), `strength_reduce` (Mul→Shl), `tail_call` detector ✅. Ouverts : `dominator_tree`, `cse`, `licm`, `bounds_check_elim`, `null_check_elim`, `refcount_elision`, `tail_call_elim` rewriter HIR-side |
| 4 | Analyses informationnelles | ⚠️ partial — `purity` ✅, `termination` ✅. Ouverts : `aliasing` (TBAA scoped), `escape_param` (nocapture), `param_mutation` (readonly/writeonly), `devirtualize`, `loop_shape` |
| 5 | Refactoring architecture (file splits + helper centralisation + tunables) | ⚠️ partial — splits >400 LoC landed ; reste `LowerCtx` (33 champs) + `EmitState` (321 LoC, 6 caches) |
| 6 | Polish & micro-optims (metadata mineurs, SCCP, dead store, switch tables) | ❌ |
| 7 | Validation & benchmarking complet vs clang/rustc/gcc à -O0/O2/O3 | ❌ |

**Cibles de gain** :
- `-O0` vs C++ `-O0` : +80% min
- `-O0` vs C++ `-O2` : -10% à +30%
- `-O2` vs C++ `-O2` : +10% min
- `-O3` vs C++ `-O3` : +5% min

| Phase | Effort | Gain -O0 vs C++-O0 | Gain -O2 vs C++-O2 | Gain cumulé |
|---|---|---|---|---|
| Phase 3 (restant) | 3-4 sem | **+80%** | +10% | +25% sur -O2 |
| Phase 4 (restant) | 2-3 sem | +85% | +15% | +30% sur -O2 |
| Phase 5 | 2 sem | (refactor only — qualité) | | |
| Phase 6 | 1-2 sem | +90% | +18% | +33% sur -O2 |
| **Cible finale** | restant | **+100% à +120%** | **+15 à +30%** | **+45% sur -O2** |

### 12.8 Extensions à `axle_hir::HirProgram` (analyses descendantes)

```rust
pub struct HirProgram {
    // existant...
    pub functions: Vec<HirFunction>,
    pub types: Vec<(TypeId, HirTypeDef)>,
    pub may_throw: HashSet<FunctionId>,

    // NEW — résultats d'analyses informationnelles :
    pub purity: HashMap<FunctionId, PurityInfo>,
    pub termination: HashMap<FunctionId, TerminationInfo>,
    pub aliasing: AliasingMap,
    pub escape_params: HashMap<FunctionId, ParamEscapeMask>,
    pub param_mutation: HashMap<FunctionId, ParamMutationMask>,
    pub devirtualize: HashMap<HirNodeId, Vec<FunctionId>>,
    pub loop_shape: HashMap<HirNodeId, LoopShapeInfo>,

    // NEW — Vec<HirNodeId> bounds-checks éliminés (info pour codegen).
    pub elided_bounds_checks: HashSet<HirNodeId>,
    pub elided_null_checks: HashSet<HirNodeId>,
}

pub struct PurityInfo {
    pub memory_effect: MemoryEffect,
    pub no_free: bool,
    pub no_sync: bool,
}

pub enum MemoryEffect {
    None,                  // memory(none) — readnone
    ReadOnly,              // memory(read) — readonly
    WriteOnly,             // memory(write)
    ArgMemRead,            // memory(argmem: read)
    ArgMemWrite,           // memory(argmem: write)
    ArgMemReadWrite,       // memory(argmem: readwrite)
    InaccessibleMem,       // memory(inaccessiblemem: readwrite)
    All,                   // memory(readwrite) — par défaut
}

pub struct TerminationInfo {
    pub will_return: bool,    // willreturn
    pub must_progress: bool,  // mustprogress
}
```

### 12.9 Diagnostic — où la responsabilité est mal placée

#### Dans `axle_codegen`

| Module actuel | Problème | Responsabilité réelle |
|---|---|---|
| `param_attrs.rs` (72 LOC) | Trop limité : juste `noalias`. Manque l'attribute deriver complet. | → `optimization/param_attrs/` (multiplexé) |
| `inline_hint.rs` (79 LOC) | Couvre juste `alwaysinline`. Manque `cold`, `hot`, `inlinehint`. | → `optimization/fn_attrs/` |
| `runtime_attrs.rs` (96 LOC) | Hardcode `nounwind`, `noreturn`, `noalias-return`. Pas extensible. | → `optimization/runtime_attrs/` avec table |
| `loops/metadata.rs` (96 LOC) | Bien structuré ✓ | → garder, étendre |
| `mem/index.rs`, `mem/field.rs` | Mélange GEP cache + load. Pas d'attachement de metadata. | Séparer load/store en sous-helpers metadata-aware |
| `ops/mod.rs` (385 LOC) | Mélange dispatch + cache + numeric coerce + sdiv guard. | Split : `ops/{dispatch, cache, float, int, bit, unary}.rs` |
| `calls.rs` (243 LOC) | Mélange dispatch + post-call check + purity analysis | Split : `calls/{dispatch, purity, post_call}.rs` |

#### Dans `axle_sema`

| Module actuel | Problème | Responsabilité réelle |
|---|---|---|
| `transforms/` (4 passes) | Trop pauvre. Manque DCE/CSE/LICM/strength_reduce/etc. | → `transforms/` enrichi (voir §12.1) |
| `bounds/{infer, propagate}` | Fait l'analyse mais **pas d'élimination de bounds-check** | Ajouter `bounds_check_elim/eliminator.rs` |
| `null_propagate.rs`, `null_scope.rs` | Idem | Ajouter `transforms/null_check_elim.rs` |
| `analysis/may_throw.rs` | Bonne structure ✓ | → modèle pour autres analyses |
| `hir_builder/mod.rs` (352 LOC) | Pipeline hardcodé. **Pas de configurabilité.** | → `hir_builder/pipeline.rs` configurable |
| `assignability.rs` (633 LOC) | Trop monolithique | Split par catégorie de type |

#### Dans `axle_hir`

| Module actuel | Problème | Responsabilité réelle |
|---|---|---|
| `expr.rs` (672 LOC) | OK — types HIR | À garder |
| Pas de module `optimization_hints/` | Hints opti éparpillés (`@vectorize`, `@noalias`, `@fast`) | Créer `axle_hir/optimization_hints.rs` |
| Pas de `purity_info` sur `HirFunction` | `may_throw` séparé, mais pas de `is_pure`/`is_readonly` | Étendre `HirFunction` avec `PurityInfo` struct |
