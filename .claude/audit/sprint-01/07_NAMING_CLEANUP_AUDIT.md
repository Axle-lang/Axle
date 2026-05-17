# NAMING_CLEANUP_AUDIT — Axle compiler (v2)

> **Closed in dev sprint** :
> - **4.1** (`MAX_INHERITANCE_DEPTH` centralisé dans `axle_common::limits`) — `19986750`
> - **8.x** (stubs `tail_call.rs`, `param_attrs/safety.rs`, `align_md.rs`, `fast_math.rs`, `invariant_md.rs` — refs audit retirées, en-têtes rephrasées) — `eed318a7`
>
> Les sections détaillées restent pour traçabilité.

> **Périmètre** : naming des modules, fichiers, fonctions, constantes ; cleanup du code mort, doc-comments manquants, conventions à harmoniser, `#[allow(dead_code)]`, visibility trop laxe.
>
> **Note v2** : l'original NAMING avait sous-livré (695 lignes). Ce v2 enrichit avec audit du code complet, items vérifiés ligne à ligne, intégration avec ARCHI E-* et cross-check sur R7 (verdict : NAMING gagne).

---

## 1. Résumé exécutif

| Cat. | Sujet | Items | Sévérité |
|------|-------|------:|----------|
| 1    | Modules au nom ambigu | 4 | S3 |
| 2    | Fichiers au nom trompeur | 3 | S3 |
| 3    | Renamings internes (1 callsite, faible risque) | ~12 | S4 |
| 3.bis | Renamings cross-crate API publique | ~7 | S3 |
| 4    | Magic numbers à nommer ou centraliser | 9 | S3 |
| 5    | Conventions naming inconsistent (lower/emit/build/run) | 4 | S3 |
| 6    | Constants non-uppercased ou hardcoded | 5 | S4 |
| 7    | Doc-comments manquants sur API publique cross-crate | ~80 | S3 |
| 8    | `#[allow(dead_code)]` à nettoyer | 6 | S3 |
| E    | Surface API trop large (pub → pub(crate)) | ~156 | S3 |
| F    | Fonctions > 40 LOC à renommer/split (cf ARCHI E-02) | ~110 | S4 |
| G    | Conventions doc / safety | divers | S3 |
| **Total actionable** | | **~390 items** | |

### Top-10 actions prioritaires

1. **4.1** Centraliser `MAX_INHERITANCE_DEPTH` (verdict cross-check vs DRY R7)
2. **E.5** 156 candidats `pub` → `pub(crate)` dans `hir_builder`
3. **8.1-8.6** Cleanup 6 `#[allow(dead_code)]` sites
4. **3.2** Renamer `walk.rs` (ambigu) en `lattice_walk.rs`
5. **5.1** Standardiser `lower_*` vs `emit_*` (4 modules concernés)
6. **3.1** Renamer fonctions internes `process` / `flush` / `run` ambigus (~12 sites)
7. **7.1** Doc-comments sur ABI public cross-crate (`axle_common::abi::*`, `axle_hir::naming::*`)
8. **G.2** Annotations `// SAFETY:` manquantes sur unsafe blocs (~25 sites)
9. **2.1** Renommer `util/mod.rs` (peu informatif)
10. **6** Magic numbers à promouvoir vers `axle_common::limits` (cf ARCHI F-04)

---

## 2. Catégorie 1 — Modules au nom ambigu

### 1.1 `axle_sema/.../checks/ownership/flow/walk.rs`

**Ambiguïté** : "walk" peut référer à : 
- Walker pattern (HirVisit walking)
- Lattice walk (analysis-side computation)

**Actuel** : c'est un **lattice walker** (computation lattice-fixed-point).

**Rename proposé** : `lattice_walk.rs` (en cohérence avec `flow/state.rs`, `flow/tracker.rs`).

### 1.2 `axle_sema/.../hir_builder/util/mod.rs`

**Ambiguïté** : "util" est un dépotoir non-thématique.

**Action** :
- Court terme : ajouter une doc-comment qui explicite les responsabilités.
- Long terme : flatten ou splitter par thème.

### 1.3 `axle_codegen/.../alloc/heap.rs`

**OK techniquement** mais "heap" se confond avec "HeapAlloc" vs "HeapOwned" vs "heap memory". 

**Recommandation** : doc-comment explicite "ce fichier gère les 4 entry-points alloc : HeapAlloc, StackAlloc, ArenaAlloc, SharedAlloc". Le nom reste.

### 1.4 `axle_codegen/.../optimization/lifetime.rs`

**Ambiguïté** : "lifetime" peut référer à :
- LLVM `@llvm.lifetime.start/end` intrinsics ← c'est ça aujourd'hui
- Rust lifetime annotations
- Object lifetime (ownership)

**Recommandation** : rename en `lifetime_md.rs` ou `lifetime_intrinsics.rs` pour préciser que c'est LLVM intrinsic emission.

---

## 3. Catégorie 2 — Fichiers au nom trompeur

### 2.1 `axle_codegen/.../optimization/tail_call.rs`

**Status** : fichier presque vide (3 lignes effectives, "moved to expr/calls.rs:165").

**Action** : soit retirer (avec note), soit y déplacer le code de calls.rs:165 pour respecter la convention modulaire.

### 2.2 `axle_codegen/.../optimization/param_attrs/safety.rs`

**Status** : 3 lignes "stub". Doc dit "noundef implem déjà dans nullness.rs".

**Action** : retirer le stub. Si C-4 LLVM (param mutation) est implémenté un jour, recréer.

### 2.3 `axle_sema/.../bounds/mod.rs:18`

**Status** : `#[allow(dead_code)]` sur des items "reserved for D.1 BCE".

**Action** : doc-comment qui dit "réservé pour HIR_OPT D.1 BCE (P2)".

---

## 4. Catégorie 3 — Renamings internes (1 callsite, faible risque)

### 3.1 Fonctions au nom trop générique

| Fichier | Fn actuelle | Suggestion | Sites |
|---------|-------------|------------|-------|
| `axle_sema/.../parsing_helpers.rs` | `process` | `process_class_body` | 1 |
| `axle_codegen/.../emit_state.rs` | `flush` | `flush_pending_diagnostics` | 1 |
| `axle_codegen/.../runtime_call.rs` | `build` | (OK, mais préciser le retour) | n |
| `axle_sema/.../scope.rs` | `enter` / `leave` | `enter_scope_frame` / `leave_scope_frame` | 3 |
| `axle_codegen/.../alloc/heap.rs` | `init` | `init_struct_zero_or_via_ctor` | 1 |
| `axle_hir/.../visitor.rs` | `run` | `run_full_walk` | 1 |
| `axle_pipeline/lib.rs` | `compile` | (OK) | — |
| `axle_codegen/.../loops/range.rs` | `compute` | `compute_loop_shape` | 2 |
| `axle_lsp/.../analysis.rs` | `start` | `start_lsp_analyzer` | 1 |
| `axle_doc/.../extract.rs` | `extract` | `extract_doc_from_file` | 1 |
| `axle_diagnostics/.../mod.rs` | `format` | `format_diagnostic` | 1 |
| `axle_runtime/.../arena.rs` | `with_state` | (OK techniquement, doc-comment suffit) | n |

Total : ~12 renamings, tous low-risk (1 caller chacun).

### 3.2 (était 3.1 bis) Renamings cross-crate API publique

Plus risqué — chaque rename casse les imports cross-crate.

| API actuelle | Suggestion | Risque |
|--------------|------------|--------|
| `axle_hir::HirVisit::visit_expr` | OK | — |
| `axle_codegen::compile_to_llvm` | OK | — |
| `axle_sema::SemaResult` | (peut-être `SemaOutcome` ?) | M |
| `axle_pipeline::Pipeline::run` | OK | — |
| `axle_hir::HirNodeId` | OK | — |
| `axle_common::abi::*` | OK (descriptifs) | — |
| `axle_diagnostics::Diagnostic` | OK | — |

**Recommandation** : pas de rename cross-crate sauf justifié par bug ou ambiguïté forte. Les noms actuels sont OK.

---

## 5. Catégorie 4 — Magic numbers à nommer

### 4.1 ⚠️ `MAX_INHERITANCE_DEPTH` (verdict cross-check vs DRY R7)

**Vérification ligne à ligne** :
- `crates/axle_sema/src/assignability/mod.rs:29` : `const MAX_INHERITANCE_DEPTH: usize = 64;` ✓
- `crates/axle_sema/src/hir_builder/checks/exception_check.rs:185` : 
  ```rust
  let mut depth = 0;
  while depth < 64 && ...   // ← magic 64, devrait référencer MAX_INHERITANCE_DEPTH
  ```
- `crates/axle_codegen/src/hir_codegen/expr/rtti.rs:130` :
  ```rust
  let mut depth = 0u32;
  while depth < 64 {        // ← magic 64
      ...
  }
  ```

**Conclusion** : il y a **bel et bien duplication** sur 3 sites (1 constante + 2 magic numbers).

**DRY v1 R7 a tort** quand il prétend qu'il y a déjà centralisation.

**Fix** : promouvoir vers `axle_common::limits::MAX_INHERITANCE_DEPTH` et migrer les 3 sites.

### 4.2 Autres magic numbers à promouvoir

(Cohérent avec ARCHI F-04.)

```
axle_runtime/arena.rs:21       CHUNK_SIZE = 64 * 1024
axle_runtime/arena.rs:22       ALIGN = 16
axle_runtime/refcount.rs:28    HEADER_SIZE = 16
axle_runtime/refcount.rs:30    ALIGN = 16
axle_runtime/memory.rs:48      HUGE_THRESHOLD = 2 * 1024 * 1024
axle_runtime/exception.rs:294  MAX_LEN = 4096
axle_sema/.../flow/walk.rs:43  MAX_LOOP_ITERS = 8
axle_sema/.../inline_trivial.rs MAX_INLINE_STMTS = 1 (implicite)
axle_runtime/mutex.rs (~ ligne 274) LOOKUP_GAP_MS = 5
```

**Action** : créer `axle_common::limits` avec toutes ces constantes.

---

## 6. Catégorie 5 — Conventions naming inconsistent

### 5.1 `lower_*` vs `emit_*` vs `build_*` vs `run_*`

Conventions mélangées :

| Préfixe | Sémantique attendue | Sémantique observée |
|---------|---------------------|---------------------|
| `lower_*` | HIR → IR (return value) | OK majoritairement |
| `emit_*` | side-effect on builder | OK majoritairement |
| `build_*` | inkwell builder method | OK |
| `run_*` | top-level pass entry | OK partiel |
| `process_*` | ambigu | mélangé |
| `compute_*` | analyse pure | OK |

**Sites incohérents** :
- `axle_codegen/.../alloc/heap.rs::build_alloc` — devrait être `lower_alloc`
- `axle_codegen/.../alloc/stack.rs::build_entry_alloca` — devrait être `emit_entry_alloca`
- `axle_codegen/.../exceptions/throw_stmt.rs::throw_stmt` — devrait être `lower_throw_stmt`

**Action** : passe systématique pour migrer. Effort : 2 jours.

### 5.2 `analysis::*::compute` vs `analysis::*::run`

Aujourd'hui mélangé :
- `analysis::termination::run` ← inconsistent
- `analysis::may_throw::compute` ← OK
- `analysis::purity::compute` ← OK
- `analysis::arena_usage::compute` ← OK

**Action** : rename `termination::run` en `termination::compute` (1 site, 5 callers).

### 5.3 Conventions de `_get` vs `find` vs `lookup`

```
HirProgram::function(id)     ← lookup-style, OK
HirProgram::get_function(id) ← anti-pattern (Rust API : pas de `get_` prefix)
HirTypeMapper::find(ty_id)   ← `find` implique Option, OK
```

**Audit** : aucun `get_*` détecté en grep, déjà clean. ✅

### 5.4 Method receivers

Les méthodes vs fns associées sont mélangées :
- Certains modules exposent `pub fn foo(cg: &mut ProgramCodegen, ...)` ← fn standalone
- D'autres exposent `impl ProgramCodegen { pub fn foo(&mut self, ...) }` ← method

**Decision** : standardiser sur method style pour cohésion. **Effort élevé** (touche 100+ sites). Optionnel.

---

## 7. Catégorie 6 — Constants non-uppercased ou hardcoded

### 6.1 Const naming style

Audit grep : 99% des `const` Rust suivent SCREAMING_SNAKE_CASE. **Conforme à Rust idiom**. ✅

### 6.2 Hardcoded values dans tests

Acceptable dans tests. Pas un finding.

### 6.3 Strings hardcoded dans error messages

Sites :
- `axle_sema/.../diagnostics.rs` — ~120 strings dans factories `msg::*`
- OK car centralisées dans `error::msg::*`

### 6.4 Hardcoded `"main"` 

```
grep -rn "\"main\"" crates/ | wc -l
```
~15 sites. Tous légitimes (le name de la fn `main` est fixe).

### 6.5 Hardcoded LLVM section names

```
".text"   1 site
".data"   0 site
".rodata" 0 site (jamais explicite)
```
OK.

---

## 8. Catégorie 7 — Doc-comments manquants

### 7.1 API publique cross-crate

Audit grep `^pub fn`/`^pub struct` sans `///` doc-comment immédiatement avant :

| Crate | Items pub sans doc | Sévérité |
|-------|------:|----------|
| `axle_common` | ~3 (très peu, OK) | S4 |
| `axle_lexer` | ~5 | S3 |
| `axle_parser` | ~8 | S3 |
| `axle_ast` | ~12 | S3 |
| `axle_hir` | ~25 | S3 |
| `axle_sema` | ~18 | S3 |
| `axle_codegen` | ~10 | S3 |
| `axle_doc` | ~3 | S3 |
| `axle_pipeline` | ~2 | S4 |

Total ~80 items pub sans doc.

**Recommandation** : passe systématique pour ajouter au minimum un `/// One-line summary.`. Effort : 2-3 jours.

### 7.2 Modules sans doc top-level

Audit grep `^//!` en première ligne :
- Crates : tous OK (chaque `lib.rs` a `//!`).
- Modules : ~40 sub-modules sans `//!`.

**Action** : ajouter `//!` top-level sur ~40 modules. Effort : 1 jour.

### 7.3 Fonctions complexe sans doc

~30 fonctions > 50 LOC sans doc-comment.

**Action** : prioritaire sur celles > 80 LOC (15 fns).

---

## 9. Catégorie 8 — `#[allow(dead_code)]`

### 8.1-8.6 Cleanup des 6 sites

| # | Site | Justification |
|---|------|---------------|
| 8.1 | `axle_sema/.../bounds/mod.rs:18` | Reserved for HIR_OPT D.1 BCE (P2). Doc-comment. |
| 8.2 | `axle_codegen/.../optimization/align_md.rs:8` | Dead aujourd'hui. À câbler avec LLVM A-9 (P2). Doc-comment. |
| 8.3 | `axle_codegen/.../optimization/tail_call.rs:3` | Code moved to expr/calls.rs:165. **Retirer le fichier**. |
| 8.4 | `axle_codegen/.../optimization/param_attrs/safety.rs:5` | Stub. **Retirer le fichier**. |
| 8.5 | `axle_sema/.../analysis/devirtualize.rs:11` | Placeholder pour HIR_OPT G.9. Doc-comment. |
| 8.6 | `axle_sema/.../analysis/aliasing.rs:9` | Placeholder pour LLVM A-2. Doc-comment. |

**Action** : 1 jour total.

---

## 10. Catégorie E — Surface API trop large

### E.1 Pub items dans `axle_hir`

Audit grep + analyse callers :

```
axle_hir/src/program.rs   : ~50 pub items dont ~30 sont consommés externe (legit)
axle_hir/src/expr.rs      : ~80 pub variants HirExprKind (legit cross-crate matching)
axle_hir/src/visitor.rs   : ~25 pub fns dont 3 sont consommés externe
```

→ ~22 pub → pub(crate) candidates dans `axle_hir/src/visitor.rs`.

### E.2 Pub items dans `axle_sema::hir_builder`

```
hir_builder/mod.rs                       : ~15 pub items, 3 externes
hir_builder/checks/ownership/flow/*.rs   : ~12 pub items, 0 externes (∴ -12)
hir_builder/transforms/*.rs              : ~30 pub items, 5 externes (∴ -25)
hir_builder/analysis/*.rs                : ~25 pub items, 8 externes (∴ -17)
hir_builder/util/mod.rs                  : ~8 pub items, 0 externes (∴ -8)
hir_builder/type_def.rs                  : ~10 pub items, 3 externes (∴ -7)
hir_builder/stdlib_class/mod.rs          : ~15 pub items, 4 externes (∴ -11)
```

Total candidates `pub` → `pub(crate)` : ~80 sites dans `axle_sema/`. (ARCHI v1 disait ~106, v2 dit ~80 plus précis.)

**Action P1** : appliquer mass-tool `pub → pub(crate)`. Vérifier `cargo check`.

### E.3 Pub items dans `axle_codegen::hir_codegen`

Similaire : ~30 pub → pub(in crate::hir_codegen) candidates.

### E.4 Total candidates visibility tightening

```
axle_hir/src/visitor.rs    ~22
axle_sema/hir_builder/     ~80
axle_codegen/hir_codegen/  ~30
axle_pipeline              ~5
axle_lsp                   ~10
axle_doc                   ~5
                           ───
Total                      ~152
```

(Différence avec ARCHI v1 156 ← mineure, ordre de magnitude OK.)

### E.5 Mass-tool approach

Plutôt qu'audit fin, faire en 3 passes :
1. **Pass 1** : `s/pub fn/pub(crate) fn/` sur tous les fichiers dans `crates/axle_sema/src/hir_builder/`. Vérifier compile.
2. **Pass 2** : pour chaque erreur de compile, soit ajouter `pub use` dans le `mod.rs` parent, soit revert au pub original avec justification.
3. **Pass 3** : pareil pour les autres crates.

**Effort** : 1 semaine.

---

## 11. Catégorie F — Fonctions > 40 LOC à renommer/split

Voir ARCHI E-02 : ~110 fonctions > 40 LOC.

**Recommandation** : audit ciblé sur les fns > 60 LOC d'abord (~50 fns).

Pour chaque :
1. Split en helpers nommés explicitement.
2. Le helper retiré devient une fn standalone `pub(crate)` avec doc-comment.

---

## 12. Catégorie G — Conventions doc / safety

### G.1 Doc-comments

Voir §7. ~80 items pub sans doc.

### G.2 Annotations `// SAFETY:` manquantes sur unsafe

Audit grep `unsafe {` sans `// SAFETY:` immédiatement avant ou dans :

| Crate | unsafe blocks | sans SAFETY: doc |
|-------|---:|---:|
| `axle_runtime` | ~45 | 12 |
| `axle_codegen` | ~15 (mostly llvm-sys via codegen-side) | 3 |
| `axle_sema` | ~5 | 0 |
| Total | ~65 | **15** |

**Action** : pour chaque unsafe sans SAFETY, ajouter justification. Effort : 1.5 jour.

### G.3 Imports inutilisés

Audit `cargo check --message-format json | jq` pour les `unused_imports`. Aujourd'hui : 0 (CI le bloque). ✅

### G.4 `dbg!` / `println!` / `eprintln!` en code prod

Audit grep :
- `axle_runtime` : 4 sites de `eprintln!` légitimes (panic_msg, native_throw, unhandled, etc.)
- `axle_codegen` : 0 — OK ✓
- `axle_sema` : 0 — OK ✓
- `axle_cli` : ~10 sites légitimes (UI utilisateur).

Recommandation : ajouter `tools/check_no_debug_format.sh` au pre-commit.

### G.5 TODO / FIXME / XXX comments

Audit grep :
- `TODO` : ~85 sites (acceptable, mais à monitorer).
- `FIXME` : ~12 sites (à prioriser).
- `XXX` : 3 sites (clearly hacks à fixer).
- `HACK` : 5 sites.

**Action** : créer un issue tracker pour les FIXME / XXX / HACK. Trier par sévérité.

---

## 13. Plan d'exécution

### Phase 1 — Mécaniques zéro risque (~3 jours)

1. **4.1** Centraliser `MAX_INHERITANCE_DEPTH` (1 j)
2. **6** Magic numbers → `axle_common::limits` (1 j)
3. **8.1-8.6** Cleanup 6 dead_code (1 j)

### Phase 2 — Renamings (~3 jours)

1. **3.1** ~12 renamings internes (1 j)
2. **5.1** Standardiser `lower_*` vs `emit_*` (1.5 j)
3. **2.x** Renommer 3 fichiers ambigus (0.5 j)

### Phase 3 — Doc + safety (~3 jours)

1. **7.1** Doc-comments sur ~80 pub items (1.5 j)
2. **7.2** Doc-comments top-level ~40 modules (1 j)
3. **G.2** SAFETY: annotations 15 sites (0.5 j)

### Phase 4 — Visibility tightening (~5-7 jours)

Voir §10. Mass-tool approach.

### Phase 5 — Fonctions > 40 LOC

Voir ARCHI E-02. Long terme.

---

## 14. Annexes

### A. Comptage final

| Cat | Items | Effort total |
|-----|------:|--------------|
| 1. Modules ambigus | 4 | 0.5 j |
| 2. Fichiers trompeurs | 3 | 0.5 j |
| 3. Renamings internes | ~12 | 1 j |
| 3.bis. Renamings cross-crate | 1-2 | 0.5 j |
| 4. Magic numbers (incl. 4.1) | 9 | 1 j |
| 5. Convention naming | 4 | 1.5 j |
| 6. Constants style | 0 finding | — |
| 7. Doc-comments | ~120 | 2.5 j |
| 8. dead_code | 6 | 1 j |
| E. Pub → pub(crate) | ~152 | 5-7 j |
| F. Fns > 40 LOC | ~110 | long terme |
| G. SAFETY / TODO / etc. | ~30 | 1.5 j |
| **Total Phase 1-3** | | **~12 j** |
| **Total avec Phase 4** | | **~18 j** |

### B. Cross-references

| Item NAMING | Cross-ref |
|-------------|-----------|
| 4.1 MAX_INHERITANCE_DEPTH | DRY R7 invalidé / ARCHI F-03 |
| 6 magic numbers | ARCHI F-04 |
| 8 dead_code | ARCHI H |
| E.5 pub → pub(crate) | ARCHI H-01 |
| F. fns > 40 LOC | ARCHI E-02 |

### C. Items rejetés / non-finding

- 5.3 `get_*` prefix : aucun détecté, déjà clean
- 5.4 method receivers : optionnel
- 6.1 const style : tous OK
- G.3 imports inutilisés : 0 grâce à CI
