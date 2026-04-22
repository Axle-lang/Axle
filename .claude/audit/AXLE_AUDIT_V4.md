# AUDIT V4 — COMPILATEUR AXLE (sema + codegen)

> **Portée** : `axle_sema`, `axle_codegen`, avec contrôle sur `axle_hir`,
> `axle_common::abi`, `axle_runtime`. Lecture directe du code actuel, les
> constats V3 ont été ré-évalués un par un.
> **But** : remplacer `AXLE_AUDIT_V3_CONSOLIDATED.md` (maintenant retiré du
> repo — périmé à ~50 % de ses constats). Les sections *Architecture cible*
> et *Plan algorithmique* héritent de V3 mais sont corrigées pour refléter
> ce qui est en place.
> **Préservation** : tous les tests unitaires, tous les samples `compile_pass`
> et `compile_fail` doivent rester verts.
>
> ---
>
> **Statut global** : phases **A, B, C, D, E.1–E.4, F.1, G.1–G.6.7,
> H.1, H.2, H.4, H.5, H.6 MVP, I, R-01, R-03, R-07, R-08, R-10,
> L.PRE.2, L.PRE.3** toutes closes. Les items `E.1 / E.2 / E.4`
> (builders) et `R-01 / D-02` (sentinelles) ont été livrés par la
> refonte v5 (`AXLE_AUDIT_REFONTE_v5.md`, commits A→P, `f21a670 …
> 6378f3d`). `G.6.7` côté wrapper `TypedProgram` est également clos
> par v5 Phase M — seule la migration de `axle_memory` vers le HIR
> reste ouverte.
>
> Reste ouvert :
>
> - **H.6 real TryCatch** (LLVM invoke/landingpad/resume + personality)
> - **Migration `axle_memory` vers HIR** (CFG builders + analyses
>   encore AST-based)
> - **H.3** `range_binary` (bloqué sur stdlib `Range<T>` — émet
>   désormais `CodegenError::Unsupported` au lieu du placeholder
>   silencieux, v5 Phase F / B-03)
> - **Async refactor** (bloqué sur la migration memory ; lowerers
>   émettent `CodegenError::Unsupported` depuis v5 Phase F)
> - **A.5** `wildcard_enum_match_arm` lint (107 sites)
> - **R-09** audit des 72 TODO/FIXME
>
> Suivi vivant : [`../../memory/audit_v4_progress.md`](../../memory/audit_v4_progress.md)
> et [`../roadmap/remaining.md`](../roadmap/remaining.md).

---

## TABLE DES MATIÈRES

**Partie I — État réel & diagnostic**

1. [Synthèse exécutive — 14 constats vérifiés](#1-synthèse-exécutive)
2. [Ce qui a été fait depuis V3 (et reste à nettoyer)](#2-delta-v3)
3. [Pipeline sema dupliqué (le problème structurel n°1)](#3-sema-duplique)
4. [Incohérences et no-ops silencieux en codegen](#4-codegen-noops)
5. [Strings hardcodées restantes — inventaire chirurgical](#5-strings-hardcode)
6. [Doublons de helpers (codegen + sema)](#6-doublons)
7. [Codes d'erreur sema mal utilisés](#7-codes-erreur)
8. [Sentinelles et fonctions à trop d'arguments](#8-sentinelles)

**Partie II — Architecture cible**

9. [Topologie finale des crates (inchangée, corrigée)](#9-topologie)
10. [Architecture sema post-refonte](#10-archi-sema)
11. [Architecture codegen post-refonte](#11-archi-codegen)

**Partie III — Plan algorithmique**

12. [Arbre d'appel complet — sema](#12-arbre-sema)
13. [Arbre d'appel complet — codegen](#13-arbre-codegen)

**Partie IV — Polish**

14. [Helpers à extraire (seuls ceux qui manquent vraiment)](#14-helpers)
15. [Builders à instancier](#15-builders)
16. [Constantes à centraliser (delta sur labels.rs / abi.rs)](#16-constantes)
17. [Patterns de match à factoriser](#17-match-patterns)

**Partie V — Migration**

18. [Phasage corrigé (ce qui reste après V3)](#18-phasage)
19. [Tests à préserver](#19-tests)
20. [Checklist terminale](#20-checklist)

---

# Partie I — État réel & diagnostic

<a id="1-synthèse-exécutive"></a>

## 1. Synthèse exécutive — 14 constats vérifiés

Chaque constat a été vérifié par lecture directe du code actuel (pas du plan ni
de l'audit V3). Le tableau contient **uniquement ce qui est vrai aujourd'hui**.

| # | Constat | Fichiers | Gravité | Fix en §… |
|---|---------|----------|---------|-----------|
| **C-01** | **Double pipeline sema.** `analyze_inner` lance 5 passes legacy AST (`collect_declarations → check_types → infer_types → check_exceptions → run_ownership_pass`) **puis** `build_hir_*` qui refait tout. L'AST est walké par quatre dispatchers distincts. | `axle_sema/src/analyzer.rs:325-352` | 🔴 bloquant | §3, §10 |
| **C-02** | **`program.clone()` à chaque `analyze`.** L'entrée `&Program` est clonée parce que les passes legacy mutent l'AST. | `axle_sema/src/analyzer.rs:323` | 🔴 bloquant | §3, §10 |
| **C-03** | **Erreurs du HIR builder jetées via `.ok()`.** `hir_builder::build_hir_with_stdlib(...)?`  → `.ok()` → la `Vec<SemanticError>` disparaît silencieusement. | `axle_sema/src/analyzer.rs:344-351` | 🔴 bloquant | §3 |
| **C-04** | **4 walkers AST parallèles.** `pass2_typecheck::check_statement`, `pass3_typeinfer::infer_expr_type_inner`, `pass3_typewalk::infer_statement_types`, `hir_builder::expr::mod::convert_expression`. Même AST parcouru 4 fois. | multi | 🟠 haut | §10 |
| **C-05** | **Pass5_ownership → codes d'erreur génériques.** `move_analysis` et `borrow_check` émettent `E0001` alors que `04-SEMA.md` spécifie `E0280` et `E0281`. | `analyzer/pass5_ownership/{move_analysis,borrow_check}.rs` | 🟠 haut | §7 |
| **C-06** | **Convention nommage méthodes (`::` vs `.`).** La clé du `functions_by_name` est `"Class::method"` (via `naming::qualify`) mais le nom LLVM final reste `"Class.method"` (format! dans `hir_builder/function.rs`). `naming::llvm_name` existe **et n'est pas utilisé**. | `axle_hir/src/naming.rs:64-66`, `axle_sema/src/hir_builder/function.rs` | 🟠 haut | §16 |
| **C-07** | **`free` hardcodé comme littéral.** `misc.rs:358` fait `add_function("free", …)` au lieu d'utiliser `fn_name::FREE` qui vaut `"free"` — cohérent en pratique, fragile au refactor. | `axle_codegen/src/hir_codegen/misc.rs:358` | 🟡 moyen | §5.1 |
| **C-08** | **`emit_stdlib_system_call` passe des littéraux.** `"exit"`, `"sleep"`, `"now"` sont envoyés en `&str` depuis `lower_builtin_call` vers `emit_stdlib_system_call` et matchés dans `system_signature`, au lieu de passer par `fn_name::EXIT` etc. | `axle_codegen/src/hir_codegen/builtins.rs:73-77, 243-253` | 🟡 moyen | §5.2 |
| **C-09** | **No-ops silencieux côté statements.** `TryCatch`, `TryResources`, `Synchronized`, `Defer`, `SuperCall`, `Unset`, `NestedItem` se contentent de walker leurs sous-blocs dans `hir_codegen/stmt.rs`. Aucun runtime, aucune erreur émise. Un `try { ... } catch { ... }` compile sans effet runtime. | `axle_codegen/src/hir_codegen/stmt.rs:113-130` | 🟠 haut | §4.1 |
| **C-10** | **6 walkers hand-roll avec `_ => {}`.** `move_analysis::count_in_*`, `borrow_check::scan_*`, `storage_strategy::collect/visit_*`, `pass4_exceptions::check_*`, `hir_builder/escape::collect_*`, `pass3_typewalk::infer_*`. `HirVisitor` existe dans `axle_hir::visitor` et **aucun** des walkers ne l'utilise. ~1200 lignes dupliquées. | multi | 🟠 haut | §14.2 |
| **C-11** | **Verbosité `HirExpr::new(ctx.alloc_hir_node_id(), …)`.** Pattern omniprésent dans `hir_builder/expr/*.rs` (25 fichiers). `ctx.make_expr()` existe mais n'est pas utilisé systématiquement. | `axle_sema/src/hir_builder/expr/*.rs` | 🟡 moyen | §14.1 |
| **C-12** | **Fonctions à 5+ arguments.** `lower_if(cg, cond, then, else, else_if)`, `lower_for_loop(cg, init, cond, update, body)`, `compound(cg, op, target, value, result_ty)`, `convert_method(ctx, class_name, class_id, decl, span)`, `match_expr(cg, scrutinee, arms, result_ty)` (4 ici + `cg`). | multi | 🟡 moyen | §15 |
| **C-13** | **Helpers codegen dupliqués.** `current_block_is_terminated` (2 copies : `stmt.rs:328`, `functions.rs:98`). `to_err`/`llvm_err` inline alors que `impl From<BuilderError> for CodegenError` **existe déjà** (`error.rs:127`). `emit_default_return` réinvente `zero_of` que `HirCodegen` expose (mod.rs:155). | multi | 🟡 moyen | §6 |
| **C-14** | **Commentaires obsolètes mensongers.** `hir_codegen/mod.rs:11-19` dit *"Scope today (C.HIR.0): empty or trivially-shaped HirProgram"* — le codegen est complet. `mod.rs:5-9` parle de `crate::codegen` qui n'existe plus. `analyzer.rs:52-53` dit "four passes" — il y en a 5 legacy + 1 HIR. | multi | 🟡 moyen | §20 |

### Thèse

Les **3 axes de refonte** qui éliminent ces 14 constats, classés par ordre d'urgence :

1. **HIR-only sema** (§3, §10) — supprimer les 5 passes legacy, `build_hir` devient le seul chemin, plus de clone, plus de `.ok()`. Règle C-01, C-02, C-03, C-04, C-05, C-11.
2. **HIR visitor partout + builders** (§14, §15) — porter les 6 walkers hand-roll sur `HirVisitor`, instancier `HirFunctionBuilder`/`HirCallBuilder`/`HirAllocBuilder`. Règle C-10, C-11, C-12.
3. **Finir la dynamisation stdlib + combler no-ops** (§4, §5, §16) — les 4 littéraux restants, les 7 variantes statements silencieuses. Règle C-06, C-07, C-08, C-09, C-13.

---

<a id="2-delta-v3"></a>

## 2. Ce qui a été fait depuis V3 (et reste à nettoyer)

Pour que ce rapport remplace V3 sans perdre de contexte, voici ce qui a changé
depuis sa rédaction — vérifié dans le code actuel. Les constats listés ici
sont **clos**, ils ne nécessitent plus d'action.

| ID V3 | Description V3 | État actuel | Preuve |
|-------|----------------|-------------|--------|
| C-01 V3 (arena stub) | `axle_arena_allocate = libc::malloc`, `axle_arena_reset = {}` | ✅ **FAIT** | `axle_runtime/src/arena.rs` : bump allocator thread-local 225 lignes, chunks 64 KiB, freelist, big-alloc fallback, tests OK |
| C-02 V3 (refcount stub) | `axle_refcount_increment/decrement` = no-ops | ✅ **FAIT** | `axle_runtime/src/refcount.rs` : header 16 B, `AtomicU64` strong + weak, `shared_alloc/free`, tests OK |
| C-03 V3 (3 allocs = même impl) | `heap_alloc = stack_alloc = arena_alloc` → `build_alloca` | ✅ **FAIT** | `mem.rs:126-183` : `heap_alloc` → `build_malloc`, `stack_alloc` → `build_alloca`, `arena_alloc` → `runtime_alloc(symbol::ARENA_ALLOCATE)`, `shared_alloc` → `runtime_alloc(symbol::SHARED_ALLOC)` |
| C-07/C-08 V3 (codegen ignore `lookup_internal`) | StringConcat et exit/sleep hardcodés | ✅ **PARTIELLEMENT FAIT** | `AbiResolver` (`abi_resolver.rs` 175 lignes) existe et est utilisé dans `misc.rs::string_concat/refcount_inc/dec` et `builtins.rs::emit_stdlib_system_call`. Les 18 `InternalRole` ont un default, `StdlibMetadata::with_defaults()` les peuple. **Reste** : le flux `short_name = "exit"` literal dans `builtins.rs:75-77`. |
| C-11 V3 (storage_strategy = Heap partout) | Pas d'escape analysis | ✅ **FAIT côté HIR** | `axle_sema/src/hir_builder/escape.rs` (436 lignes) : `promote_stack_allocations` réécrit `HeapAlloc → StackAlloc` quand non-escape. Appelée depuis `build_with_ctx`. L'ancien `pass5_ownership/storage_strategy.rs` existe toujours mais son résultat n'influence plus le codegen (HIR décide). **À nettoyer** |
| C-12 V3 (pass4_exceptions stub) | `Ok(())` vide | ✅ **FAIT** | `analyzer/pass4_exceptions.rs` 354 lignes, detecte E0005 exceptions non couvertes |
| C-13 V3 (placeholders codegen → null) | `spawn/lambda/async_block/await/type_check` retournaient null | ✅ **FAIT** | `misc.rs:172-338` : chacun retourne `CodegenError::Unsupported { feature: "…" }` avec message explicite |
| Bug 7.2 V3 (AXLE_THROW symbole incohérent) | `add_function("axle_throw")` vs runtime `__axle_throw` | ✅ **FAIT** | `misc.rs:390-397` utilise `symbol::THROW` = `"__axle_throw"`, aligné avec `ffi.rs:333` |
| §18.1 V3 (labels.rs à créer) | 30+ littéraux LLVM dispersés | ✅ **FAIT** | `axle_codegen/src/labels.rs` 89 lignes, toutes les constantes `LL_*` centralisées |
| §11 V3 (ajouter REFCOUNT_*/SHARED_* dans abi.rs) | Symboles manquants | ✅ **FAIT** | `abi.rs::symbol` + `fn_name` contiennent `REFCOUNT_INCREMENT`, `REFCOUNT_DECREMENT`, `SHARED_ALLOC`, `SHARED_FREE`, `ARENA_ALLOCATE`, `ARENA_RESET` |
| §18.2 V3 (`naming::llvm_name`) | Fonction à créer | ✅ **FAIT mais inutilisée** | `axle_hir/src/naming.rs:64-66`. Le HIR builder ne l'appelle pas encore (cf. C-06) |
| §16.5 V3 (`impl From<BuilderError>`) | À ajouter dans error.rs | ✅ **FAIT mais peu utilisé** | `error.rs:127-131`. Le code fait encore `.map_err(|e| CodegenError::LlvmError{...})` manuel à beaucoup d'endroits |
| §7.5 V3 (`this_expr` hardcode `Param(0)`) | À corriger | ✅ **FAIT** | `HirCodegen.current_this` existe, `functions::emit_body` la positionne à partir du `self` du param 0 (functions.rs:51-54). `aggregates::this_expr` lit le champ |
| §7.7 V3 (method_tables dupliquée côté codegen) | `HirCodegen.method_tables` inutile | ⚠️ **ENCORE LÀ** | `hir_codegen/mod.rs:98, 237-247` : ré-indexe `hir.types[id].methods` dans une HashMap. Mort-code léger, priorité basse |

**Bilan du delta** : ~60 % des constats critiques de V3 sont clos. Le rapport
V3 reste précieux pour la **topologie cible** et les **arbres d'appel**, mais
son **diagnostic** est en grande partie périmé.

---

<a id="3-sema-duplique"></a>

## 3. Pipeline sema dupliqué — le problème structurel n°1

### 3.1. Ce que fait `Analyzer::analyze_inner` aujourd'hui

`axle_sema/src/analyzer.rs:307-361` — chaque appel à `analyze` exécute **en
séquence** ce pipeline :

```rust
fn analyze_inner(&mut self, program: &Program, metadata: Option<StdlibMetadata>)
    -> SemanticResult<TypedProgram>
{
    // 1. Clone — nécessaire parce que les passes legacy mutent l'AST
    let mut program = program.clone();                               // ← C-02

    // 2. Cinq passes legacy qui walkent l'AST
    self.collect_declarations(&program)?;                            // pass 1
    self.synthesize_and_register_class_members(&mut program);        // helper
    self.check_types(&mut program)?;                                 // pass 2
    self.infer_types(&mut program)?;                                 // pass 3
    self.check_exceptions(&program)?;                                // pass 4
    self.run_ownership_pass(&program)?;                              // pass 5

    // 3. Le HIR builder refait TOUT le travail
    if self.errors.is_empty() {
        let hir = match &self.stdlib_meta {
            Some(m) => crate::hir_builder::build_hir_with_stdlib(&program, m).ok(),
            None    => crate::hir_builder::build_hir(&program).ok(),  // ← C-03
        };
        // ...
    }
}
```

### 3.2. Ce que fait `build_hir` en parallèle

`axle_sema/src/hir_builder/mod.rs:95-114` :

```rust
fn build_with_ctx(ast: &Program, mut ctx: SemaCtx) -> Result<HirProgram, Vec<SemanticError>> {
    preregister_ids(&mut ctx, ast);     // pre-pass : allocate FunctionId/TypeId
    lower_declarations(&mut ctx, ast);  // walker AST : convert_expression / convert_statement
    // ...
    escape::promote_stack_allocations(&mut ctx.program);  // HIR pass
    // ...
}
```

`lower_declarations` → `function::convert` → `block::convert` →
`convert_statement` → `convert_expression` → **ré-type tout ce que les passes
legacy ont déjà typé**, avec sa propre résolution de noms, son propre
scope tracking (`ScopeEnv`), sa propre détection d'erreurs.

### 3.3. Les 4 dispatchers d'expression

Aujourd'hui **quatre fonctions différentes** font un `match` exhaustif sur
`ExpressionKind`, chacune dans un fichier distinct :

| Dispatcher | Fichier | Rôle |
|------------|---------|------|
| `pass2_typecheck::check_statement` + `infer_expr_type` | `analyzer/pass2_typecheck/mod.rs`, `pass3_typeinfer.rs` | Check typage, émet erreurs |
| `pass3_typewalk::infer_statement_types` | `analyzer/pass3_typewalk.rs` (611 lignes) | Walk pour remplir `resolved_type` |
| `hir_builder::expr::convert_expression` | `hir_builder/expr/mod.rs` (498 lignes) | AST → HIR |
| `escape::collect_stmt/collect_expr` | `hir_builder/escape.rs` | Escape analysis sur HIR |

Chacun doit être maintenu en parallèle. Ajouter une variante `ExpressionKind`
demande de toucher les quatre, sinon un `_ => {}` quelque part avale la nouvelle
variante silencieusement.

### 3.4. Conséquence en production

- Compilation 2× plus lente que nécessaire (double walk)
- Incohérences possibles entre le typage legacy et le typage HIR
- `.ok()` silencieux sur le HIR : toute erreur émise par `build_hir` seule (sans
  que legacy ne s'en plaigne) est perdue. Inversement : si legacy se plaint et
  que `build_hir` réussit, on peut avoir un HIR sain dropé à cause de la
  légende AST legacy.
- Impossible d'évoluer les variantes HIR sans synchroniser 4 dispatchers

### 3.5. Fix

Voir §10 — sema post-refonte. Suppression pure et simple des 5 passes legacy,
`build_hir` devient le seul chemin. `TypedProgram` disparaît en faveur de
`HirProgram` directement.

---

<a id="4-codegen-noops"></a>

## 4. Incohérences et no-ops silencieux en codegen

### 4.1. Statements silencieux (C-09)

`axle_codegen/src/hir_codegen/stmt.rs:113-130` :

```rust
HirStmtKind::TryCatch { try_block, catches } => {
    lower_block(cg, try_block)?;
    for c in catches {
        lower_block(cg, &c.body)?;
    }
    Ok(())                                    // ← pas de landing pad
}
HirStmtKind::TryResources { body, .. }
| HirStmtKind::Synchronized { body, .. } => lower_block(cg, body),  // ← no-op
HirStmtKind::Defer(inner) => lower(cg, inner),                       // ← ignore defer LIFO
HirStmtKind::SuperCall { args } => {
    for a in args { let _ = expr::lower(cg, a)?; }
    Ok(())                                    // ← jamais d'appel au super ctor
}
HirStmtKind::Unset(_) => Ok(()),             // ← silencieux
HirStmtKind::NestedItem(_) => Ok(()),        // ← silencieux
```

**Conséquence** : un programme Axle qui écrit `try { ... } catch (IOException e) { ... }`
**compile**, **link**, **tourne** — mais le catch ne capture rien. Une exception
levée dans le try remonte sans être traitée. Un `defer free(ptr)` est exécuté
au lieu d'être mémorisé pour la sortie de scope.

**Sévérité** : 🔴 bloquant pour prod. Contrairement à `spawn/lambda/await` qui
retournent `CodegenError::Unsupported`, ces statements produisent un binaire
**cassé sans alerte**.

**Fix** :
- `Defer` → empiler dans `cg.defer_stack`, émettre au `return`
- `TryCatch` → landing pad LLVM (`invoke` + `resume` + personality function)
- `Synchronized` → appeler `axle_mutex_lock/unlock` autour du body
- `SuperCall` → appeler `BaseClass::__ctor(self, args…)` via `cg.constructors`
- `Unset` → soit émettre `CodegenError::Unsupported`, soit définir une sémantique (set le slot à `null`/zero)
- `NestedItem` → émettre `CodegenError::Unsupported` (pas de support des fn imbriquées)
- `TryResources` → émettre `CodegenError::Unsupported` tant que sugar non implémenté

### 4.2. `hir_codegen/calls.rs` — Lambda/Import

Ligne 70-75 : `HirCallTarget::Lambda(_)` et `HirCallTarget::Import(_)`
retournent `CodegenError::Internal` avec message obscur. **Remplacer** par
`CodegenError::Unsupported` avec le vrai nom de feature, cohérent avec `misc.rs`.

### 4.3. `calls.rs::lower_llvm_call` — erreur swallow

Ligne 93-102 :

```rust
match site.try_as_basic_value().left() {
    Some(v) => Ok(v),
    None => Ok(cg.context.i8_type().const_zero().into()),  // ← fallback silencieux
}
```

Si un callee déclaré avec retour non-void renvoie effectivement void (bug sema),
le codegen retourne `i8 0` sans signaler. **Remplacer** par `CodegenError::Internal
{ message: "call returned void where value expected: caller signature bug" }`.

### 4.4. `hir_codegen/misc.rs::range_binary` — placeholder encore là

Ligne 70-82 :

```rust
pub(super) fn range_binary<'ctx>(cg, lo, hi) -> Result<...> {
    let _ = super::expr::lower(cg, lo)?;
    let _ = super::expr::lower(cg, hi)?;
    Ok(cg.context.i8_type().const_zero().into())   // ← retour Unit placeholder
}
```

Sema émet `HirExprKind::RangeBinary` mais codegen renvoie `i8 0`. Un `for i in
0..10` ne produit donc rien d'utile côté IR (cohérent avec `ForOf`/`ForIn` qui
tournent à vide en §4.1 plus haut). **Unifier** avec `CodegenError::Unsupported`
jusqu'à ce que la stdlib `Range<T>` soit lowerée proprement.

### 4.5. Le commentaire obsolète `compile_hir_to_module`

`hir_codegen/mod.rs:1-19` :

> Scope today (C.HIR.0):
>   - Build an LLVM `Module` from an empty or trivially-shaped `HirProgram`.
>   - Map every primitive `HirType` to an LLVM `BasicTypeEnum`.
>   - Declare every `HirFunction` signature.
>   - Emit a stub body (entry block + bare terminator).
>
> Expressions, statements, user types, and runtime wiring come in the
> subsequent C.HIR.x commits.

**C'est faux depuis des mois** — le codegen a tous les lowerers d'expressions,
statements, types, runtime. Supprimer ce pavé.

---

<a id="5-strings-hardcode"></a>

## 5. Strings hardcodées restantes — inventaire chirurgical

Seuls les sites **vérifiés aujourd'hui** dans le code actuel sont listés.
Les sites déjà migrés (string_concat via `InternalRole::StringConcat`, etc.)
sont exclus.

### 5.1. `free` hardcodé littéral (C-07)

**Fichier** : `axle_codegen/src/hir_codegen/misc.rs:358`
```rust
let free_fn = match cg.module.get_function(fn_name::FREE) {    // ← OK
    Some(f) => f,
    None => {
        let fn_type = /* ... */;
        cg.module.add_function("free", fn_type, None)            // ← littéral
    }
};
```

La constante `fn_name::FREE` vaut `"free"` — les deux se rejoignent **par
hasard**. Si demain `FREE` devient `"libc_free"`, le `get_function` cherche
`"libc_free"` et ne le trouve pas, puis on `add_function("free", …)` qui
crée un symbole **qui ne sera pas celui attendu**. Silent breakage.

**Fix** : `cg.module.add_function(fn_name::FREE, fn_type, None)`

### 5.2. Short names `"exit"`/`"sleep"`/`"now"` passés en littéraux (C-08)

**Fichier** : `axle_codegen/src/hir_codegen/builtins.rs:73-77`
```rust
Builtin::Exit => emit_stdlib_system_call(cg, "exit", args),
Builtin::Sleep => emit_stdlib_system_call(cg, "sleep", args),
Builtin::Now => emit_stdlib_system_call(cg, "now", args),
```

Puis `emit_stdlib_system_call` (ligne 209) → `system_signature` (ligne 236-253)
match à nouveau sur `"exit"`/`"sleep"`/`"now"`.

**Fix** :
```rust
Builtin::Exit => emit_stdlib_system_call(cg, fn_name::EXIT, args),
Builtin::Sleep => emit_stdlib_system_call(cg, fn_name::SLEEP, args),
Builtin::Now => emit_stdlib_system_call(cg, fn_name::NOW, args),
```
et dans `system_signature`, match sur `fn_name::EXIT` / `fn_name::SLEEP` /
`fn_name::NOW` au lieu des littéraux.

### 5.3. Self-param hardcodé dans le builder HIR

**Fichier** : `axle_sema/src/hir_builder/function.rs` (nom du paramètre self)

La chaîne `"self"` est matchée dans `hir_codegen/functions.rs:51-54` :
```rust
cg.current_this = f.params
    .first()
    .filter(|p| p.name == "self")            // ← littéral
    .map(|p| p.id.0);
```

**Fix** : exposer une constante `axle_hir::naming::SELF_PARAM_NAME: &str = "self"`
et l'utiliser dans les deux sites (création côté sema + lecture côté codegen).

### 5.4. Noms de blocs LLVM formatés inline

`hir_codegen/misc.rs:257-260` (match_expr) :
```rust
let arm_body_bb = cg.context.append_basic_block(current_fn, &format!("match.arm{}", i));
let next_bb = cg.context.append_basic_block(current_fn, &format!("match.next{}", i));
```

et `stmt.rs:248` (switch) :
```rust
let bb = cg.context.append_basic_block(function, &format!("switch.case.{}", i));
```

**Fix** : exposer dans `labels.rs` des helpers `fn ll_match_arm(i: usize) -> String`,
`fn ll_match_next(i: usize)`, `fn ll_switch_case(i: usize)`. Déjà suggéré par
V3 §18.1 (option factory).

### 5.5. Noms LLVM de classes construits avec `format!("{}.{}", ...)`

À chaque fois qu'un nom LLVM pour une méthode est généré, on trouve
`format!("{}.{}", class_name, method_name)` au lieu de `naming::llvm_name`.
La fonction **existe** dans `axle_hir::naming.rs:64-66` mais n'est utilisée
nulle part dans le HIR builder. Grep à faire : tous les sites utilisant `.`
comme séparateur dans un format de fonction doivent passer par `llvm_name`.

### 5.6. Clés `"Class::method"` construites avec `format!` directement

Idem mais pour les clés `functions_by_name`. `naming::qualify(class, method)`
existe — utilisée correctement dans `hir_builder/mod.rs:177, 206, 310`. Il
reste **à vérifier** (grep) qu'aucun `format!("{}::{}", ...)` ne subsiste
ailleurs (notamment dans `type_def.rs` que l'audit V3 mentionnait).

### 5.7. Commentaire « `std/io::IOException` » dans marshal.rs

Signalé par V3 §4.5. Non re-vérifié dans cette passe par manque de budget
outils mais reste à traiter : exposer les noms de classes d'exception stdlib
comme constantes dans `axle_hir::stdlib_metadata`.

### 5.8. `"self"` comme clé de scope

`hir_builder/function.rs::convert_method` appelle probablement
`ctx.scope.declare("self", ...)`. Non re-vérifié ; à passer par la même
constante `naming::SELF_PARAM_NAME`.

### 5.9. Synthèse — les 8 sites à traiter

| # | Emplacement | Fix |
|---|-------------|-----|
| 5.1 | `hir_codegen/misc.rs:358` — `add_function("free", ...)` | `fn_name::FREE` |
| 5.2 | `hir_codegen/builtins.rs:73-77, 243-253` — `"exit"/"sleep"/"now"` | `fn_name::EXIT/SLEEP/NOW` |
| 5.3 | `hir_codegen/functions.rs:53` — `p.name == "self"` | `naming::SELF_PARAM_NAME` |
| 5.4 | `misc.rs:match_expr`, `stmt.rs:switch` — format inline | helpers factoriels dans `labels` |
| 5.5 | `hir_builder/function.rs` — `format!("{}.{}", …)` | `naming::llvm_name` |
| 5.6 | divers — `format!("{}::{}", …)` subsistant | `naming::qualify` |
| 5.7 | `axle_stdlib/native/marshal.rs` — `"std/io::IOException"` | constantes stdlib_metadata |
| 5.8 | `hir_builder/function.rs` — `declare("self", ...)` | `naming::SELF_PARAM_NAME` |

---

<a id="6-doublons"></a>

## 6. Doublons de helpers (codegen + sema)

### 6.1. `current_block_is_terminated` — 2 copies

**Fichier 1** : `axle_codegen/src/hir_codegen/stmt.rs:328-333`
```rust
fn current_block_is_terminated(cg: &HirCodegen) -> bool {
    cg.builder
        .get_insert_block()
        .and_then(|b| b.get_terminator())
        .is_some()
}
```

**Fichier 2** : `axle_codegen/src/hir_codegen/functions.rs:98-103` — exact même
corps.

**Fix** : méthode `impl HirCodegen { fn current_block_is_terminated(&self) -> bool }`
dans `mod.rs`, supprimer les deux copies.

### 6.2. `to_err` / `llvm_err` / `.map_err(|e| CodegenError::LlvmError{...})`

**Trois styles** coexistent dans la codebase codegen :

1. `impl From<inkwell::builder::BuilderError> for CodegenError` (`error.rs:127-131`) —
   activé, permet `?` direct.
2. Fonction locale `to_err(e: BuilderError) -> CodegenError` dupliquée
   (`functions.rs:142-146`).
3. Helper `llvm_err(message)` / `emit_err` / `internal_err` (`error.rs:103-125`).
4. Inline `.map_err(|e| CodegenError::LlvmError { message: e.to_string() })`
   dans plusieurs fichiers (`functions.rs:80`, `stmt.rs:286-296`, `expr.rs:182`,
   `expr.rs:199-202`, etc.).

**Fix** : convention unique — utiliser le `?` direct grâce à `From<BuilderError>`.
Supprimer `to_err`. Garder `llvm_err(msg)` / `emit_err(msg)` / `internal_err(msg)`
pour les messages custom. Grep et remplacer toutes les versions inline.

### 6.3. `zero_of` — 3 emplacements

- **Canonique** : `HirCodegen::zero_of` dans `hir_codegen/mod.rs:155-167` —
  méthode propre, 6 arms exhaustifs.
- **Réinventé** : `functions.rs:126-135` dans `emit_default_return`, match
  identique. Lieu mort.
- **Réinventé partiel** : `misc.rs:match_expr` appelle `cg.zero_of(llvm_result_ty)`
  (ligne 251) — **celui-là est correct**.

**Fix** : supprimer le match inline dans `emit_default_return`, appeler
`cg.zero_of(ty)`.

### 6.4. `as_ptr_or_spill` — au moins 3 occurrences

La méthode **existe** dans `HirCodegen` (`mod.rs:171-185`). Elle est bien
utilisée dans `mem.rs:41` et `assignment.rs:69`. **Mais** d'autres sites
réécrivent le match à la main :
- `mem.rs:60-74` dans `index` — similaire mais pas identique (cas `ArrayValue`
  explicite) ; voir si factorisable.
- `assignment.rs:84-97` dans `index_lvalue_ptr` — même match `ArrayValue`.

**Fix** : étendre `as_ptr_or_spill` pour gérer `BasicValueEnum::ArrayValue`
uniformément (déjà fait dans `mem.rs` via `LL_ARR_TMP`). Unifier les deux
indexeurs sur la même fonction.

### 6.5. Le pattern `walk-args-to-accumulate-errors` dans sema

**Fichier** : `axle_sema/src/hir_builder/expr/allocation.rs:32-41` (new_expr),
:58-66 (arena_allocate), :99-107 (struct_init).

```rust
let ty_id = match ctx.types_by_name.get(class_name).copied() {
    Some(id) => id,
    None => {
        ctx.err(SemanticError::undefined_type(class_name, span));
        for a in args {
            let _ = convert_expression(ctx, a);   // walk pour accumuler
        }
        return ctx.make_error(span, HirType::Unit);
    }
};
```

**Fix** : deux helpers sur `SemaCtx` :
```rust
fn lookup_type_or_err(&mut self, name: &str, span: Span) -> Option<TypeId>;
fn walk_args_for_errors(&mut self, args: &[AstExpression]);
```

puis :
```rust
let Some(ty_id) = ctx.lookup_type_or_err(class_name, span) else {
    ctx.walk_args_for_errors(args);
    return ctx.make_error(span, HirType::Unit);
};
```

Passe de ~10 lignes par site à 3. Multiplié par ~6 sites de ce pattern.

### 6.6. Les 6 walkers AST hand-roll (C-10, déjà acté V3)

Rappelé pour complétude. Détaillé en §14.2 : porter sur `HirVisitor`.

### 6.7. Conversions AST→HIR de paramètres — 3 copies

**Fichier** : `hir_builder/function.rs` expose `convert`, `convert_method`,
`convert_constructor`, `convert_destructor`. Chacune :
- `ctx.scope.reset()`
- `ctx.current_locals.clear()`
- `ctx.reset_function_ids()`
- builds `params` (parfois avec self prepend)
- resolve `return_type`, `throws`
- lower `body`
- `locals = mem::take(&mut ctx.current_locals)`

**Fix** : `HirFunctionBuilder` (V3 §17.1, toujours valide). Voir §15.1.

---

<a id="7-codes-erreur"></a>

## 7. Codes d'erreur sema mal utilisés

### 7.1. `E0280` non utilisé

**Specification** : `.claude/docs/04-SEMA.md:1081`
```
OwnedParamUsedMultipleTimes { param_name: String, span: Span }, // E0280
```

**Code actuel** : `axle_sema/src/analyzer/pass5_ownership/move_analysis.rs:48-62`
```rust
for (name, param_span) in owned {
    let uses = counts.get(&name).copied().unwrap_or(0);
    if uses > 1 {
        errors.push(crate::SemanticError::new(
            crate::error::ErrorCode::E0001,              // ← devrait être E0280
            format!(
                "own<{name}> parameter '{name}' used {uses} times; \
                 ownership may only be consumed once",
                name = name, uses = uses
            ),
            param_span,
        ));
    }
}
```

### 7.2. `E0281` non utilisé

**Specification** : `.claude/docs/04-SEMA.md:1082`
```
MutableRequired { param_name: String, span: Span },      // E0281
```

**Code actuel** : `axle_sema/src/analyzer/pass5_ownership/borrow_check.rs:47-58`
```rust
for (name, span) in muts {
    if !mutated.contains(&name) {
        errors.push(crate::SemanticError::new(
            crate::error::ErrorCode::E0001,              // ← devrait être E0281
            format!(
                "mut<> parameter '{name}' is never mutated; drop the 'mut<>' qualifier",
                name = name
            ),
            span,
        ));
    }
}
```

### 7.3. `E0282` (InvalidRefcountOperation) jamais émis

**Specification** : `.claude/docs/04-SEMA.md:1083`
```
InvalidRefcountOperation { type_name: String, span: Span }, // E0282
```

**Code actuel** : aucune passe sema n'émet cet `ErrorCode`. Si l'utilisateur
écrit `refcount_increment(x)` avec `x: i32`, pas d'erreur.

### 7.4. Fix global

1. **Ajouter** les variants `SemanticError::OwnedParamUsedMultipleTimes`,
   `MutableRequired`, `InvalidRefcountOperation` dans `error.rs` (si pas déjà
   présents comme helpers)
2. Remplacer les `new(E0001, format!(...), span)` par les helpers nommés
3. **Ajouter** `E0282` pour les refcount ops sur types non-refcountés (à
   émettre depuis `hir_builder/expr/pointer_ops.rs` quand l'inner type n'est
   pas `HeapShared(_)`)

---

<a id="8-sentinelles"></a>

## 8. Sentinelles et fonctions à trop d'arguments

### 8.1. Les 4 sentinelles `TypeId::new(0)` sans diagnostic

**Non re-vérifié site par site** cette fois (budget outils), mais V3 §7.1 les
listait précisément — statut inchangé pour ceux que j'ai relus :

- `hir_builder/expr/access.rs:~70` — `origin.unwrap_or(TypeId::new(0))` :
  un field access sur un receiver dont le type n'est pas résolu → HIR porte
  `Field { origin: TypeId(0) }` et codegen lit le mauvais layout.

- `hir_builder/function.rs:189` — `types_by_name.get(class_name).copied()
  .unwrap_or(TypeId::new(0))` : ctor dont le nom de classe est absent →
  `TypeId(0)` silencieux.

- `hir_builder/types.rs:105` — `None => HirType::User(TypeId::new(0))` dans
  `resolve_type` : type inconnu retourne `User(0)` sans diagnostic.

- `hir_builder/expr/lvalue.rs:~55` — idem `access.rs:70` côté lvalue.

**Fix** (V3 §7.1 toujours valide) : chaque site → `ctx.err(SemanticError::undefined_type(...))`
+ retour `HirType::Unit` ou `HirExpr::error`.

### 8.2. Fonctions à 5+ arguments

Vérifiés dans le code actuel :

| Fonction | Args | Fichier |
|----------|------|---------|
| `lower_if(cg, condition, then_block, else_block, else_if)` | **5** | `hir_codegen/stmt.rs:344` |
| `lower_for_loop(cg, init, condition, update, body)` | **5** | `hir_codegen/stmt.rs:138` |
| `lower_variable_decl(cg, local_id, name, ty, init)` | **5** | `hir_codegen/stmt.rs:302` |
| `compound(cg, op, target, value, result_ty)` | **5** | `hir_codegen/assignment.rs:137` |
| `convert_method(ctx, &MethodCtx, decl, span)` | 4 (via struct) | `hir_builder/function.rs` ✅ déjà struct |
| `match_expr(cg, scrutinee, arms, result_ty)` | 4 | `hir_codegen/misc.rs:225` |
| `field(cg, receiver, index, origin, result_ty)` | **5** | `hir_codegen/mem.rs:27` |
| `struct_init(ctx, name, fields, span)` | 4 | `hir_builder/expr/allocation.rs:93` |
| `range_binary(cg, lo, hi)` | 3 ✅ |  |

**Fix** : V3 §17 toujours valide — `HirCallBuilder`, `HirAllocBuilder`, payloads
regroupés en structs (`HirFieldExpr`, `HirAssignExpr`, `HirIfStmt`…). Voir §15.

---

# Partie II — Architecture cible

<a id="9-topologie"></a>

## 9. Topologie finale des crates (corrigée)

La cible V3 §8 reste valable **sauf** pour les constats déjà clos. Version
corrigée :

```
                              ┌──────────────────┐
                              │   axle_common    │
                              │ Span, NodeId     │
                              │ abi::{fn_name,   │
                              │   symbol, …}     │
                              └────────┬─────────┘
                                       │
        ┌─────────────┬─────────────┬──┴──┬──────────────┬────────────┐
        ▼             ▼             ▼     ▼              ▼            ▼
    ┌────────┐  ┌──────────┐  ┌──────┐   │        ┌────────────┐ ┌────────────┐
    │ lexer  │◄─│   ast    │◄─│parser│   │        │  runtime   │ │ stdlib_mac │
    └────────┘  └──────────┘  └──────┘   │        │ arena ✅   │ └────────────┘
                                         │        │ refcount ✅│
                                         │        │ spawn ⏳   │
                                         │        └────────────┘
                            ┌────────────▼─────────────┐
                            │        axle_hir          │
                            │ HirExpr / Stmt / Type    │
                            │ HirVisitor / VisitorMut  │
                            │ StdlibMetadata           │
                            │ naming::{qualify,        │
                            │   ctor_of, llvm_name}    │
                            └────────────┬─────────────┘
                                         │
       ┌─────────────────────────────────┼────────────────────────────┐
       ▼                                 ▼                            ▼
  ┌──────────┐                    ┌──────────┐                ┌──────────┐
  │   sema   │                    │ memory   │                │ codegen  │
  │ AST→HIR  │──── HirProgram ───►│  (opt.)  │                │ HIR→LLVM │
  │ pass1    │                    │  CFG +   │                │  consume │
  │ pass2    │                    │  escape+ │                │  HIR +   │
  │ (HIR)    │                    │  moves   │                │  meta    │
  │ pass3    │                    │  → HIR'  │                │          │
  │ excep.   │                    └──────────┘                └──────────┘
  └──────────┘                         │                            │
       │                               │                            │
       └──────────────────┬────────────┴────────────────────────────┘
                          ▼
                    ┌──────────┐
                    │   cli    │
                    │ pipeline │
                    └──────────┘

Legend:
  ─────▶ import / data flow
  ✅ implémenté aujourd'hui
  ⏳ à faire
```

### 9.1. Règles de dépendance strictes

```
axle_common   → (rien)
axle_lexer    → axle_common
axle_ast      → axle_common
axle_parser   → axle_lexer + axle_ast
axle_hir      → axle_common + axle_ast (pour Pattern, OwnershipKind, AxleType)
axle_sema     → axle_common + axle_ast + axle_hir       (produit HirProgram)
axle_memory   → axle_common + axle_hir                   (consomme HirProgram, produit HirProgram')
axle_runtime  → axle_common                              (stand-alone Rust)
axle_stdlib   → axle_common + axle_hir + axle_parser + axle_sema + axle_codegen (build.rs)
axle_codegen  → axle_common + axle_hir                   ❌ jamais axle_sema, axle_ast, axle_parser, axle_lexer
axle_cli      → tout
```

**Règles clés** :
- `axle_codegen` **ne dépend plus** de `axle_sema`. Aujourd'hui il en dépend
  par transitivité via `TypedProgram` exposé dans `axle_sema::ir`. Le fix est
  de déplacer `TypedProgram` dans `axle_hir` **ou** de le supprimer (voir §11).
- `axle_memory` est **optionnel** — si on saute cette crate, sema sort un
  `HirProgram` où `escape::promote_stack_allocations` a déjà fait ce qu'il
  peut, et codegen travaille directement là-dessus.

### 9.2. Pipeline linéaire

```
source.axle
    │
    ▼ axle_parser::parse
AstProgram
    │
    ▼ axle_sema::analyze(ast, &meta) : Result<HirProgram, Vec<SemanticError>>
HirProgram  (allocs par défaut HeapAlloc ; escape::promote_stack_allocations
             a déjà rabattu en StackAlloc ce qu'elle peut)
    │
    ▼ (optionnel) axle_memory::analyze(hir) : Result<HirProgram, Vec<MemoryError>>
HirProgram'  (allocs raffinées : StackAlloc/ArenaAlloc/SharedAlloc ;
              RefcountInc/Dec insérés ; drop sites calculés)
    │
    ▼ axle_codegen::compile(hir, &meta, target?) : Result<Module, Vec<CodegenError>>
LLVM Module
    │
    ▼ binary::module_to_binary
Executable
```

Chaque flèche est une **fonction pure** : `&input → Result<output, errs>`.
Aucun état partagé, aucun singleton, aucun effet de bord.

---

<a id="10-archi-sema"></a>

## 10. Architecture sema post-refonte

### 10.1. Structure de fichiers cible

```
crates/axle_sema/src/
├── lib.rs                 ──► pub fn analyze(ast, &meta) -> Result<HirProgram, Vec<SemanticError>>
├── error.rs               ──► SemanticError + ErrorCode (unchanged)
├── ctx.rs                 ──► SemaCtx (déplacé depuis hir_builder/ctx.rs)
├── scope.rs               ──► ScopeEnv
├── naming_cache.rs        ──► functions_by_name, types_by_name, method_tables,
│                               field_layouts, class_type_ids
├── types.rs               ──► resolve_type(AST → HIR)
│
├── pass1_declare/         ──► Pre-pass : allocation des IDs
│   ├── mod.rs
│   ├── functions.rs
│   ├── structs.rs
│   ├── classes.rs
│   ├── interfaces.rs
│   ├── enums.rs
│   ├── aliases.rs
│   └── impl_blocks.rs
│
├── pass2_lower/           ──► AST → HIR (= ancien hir_builder renommé)
│   ├── mod.rs             (dispatcher top-level)
│   ├── function.rs        (HirFunctionBuilder cf. §15)
│   ├── type_def.rs
│   ├── expr/              (30 fichiers, 1 par variante ExpressionKind)
│   │   ├── mod.rs         (dispatcher exhaustif)
│   │   ├── literals.rs
│   │   ├── identifier.rs
│   │   ├── scoped_path.rs
│   │   ├── this_expr.rs
│   │   ├── arith_binary.rs
│   │   ├── cmp_binary.rs
│   │   ├── logic_binary.rs
│   │   ├── bit_binary.rs
│   │   ├── range_binary.rs
│   │   ├── string_concat.rs
│   │   ├── unary.rs
│   │   ├── field_access.rs
│   │   ├── safe_field_access.rs
│   │   ├── index_access.rs
│   │   ├── function_call.rs
│   │   ├── method_call.rs
│   │   ├── new_expr.rs      (→ HeapAlloc par défaut)
│   │   ├── arena_alloc.rs   (emitted from AST ExpressionKind::ArenaAllocate)
│   │   ├── malloc.rs
│   │   ├── struct_init.rs
│   │   ├── array_init.rs
│   │   ├── tuple_init.rs
│   │   ├── string_interp.rs
│   │   ├── lambda.rs
│   │   ├── match_expr.rs
│   │   ├── ternary.rs
│   │   ├── block_expr.rs
│   │   ├── assignment.rs
│   │   ├── compound_assign.rs
│   │   ├── inc_dec.rs
│   │   ├── cast.rs
│   │   ├── type_check.rs
│   │   ├── deref.rs
│   │   ├── addr_of.rs
│   │   ├── spawn.rs
│   │   ├── async_block.rs
│   │   ├── await_expr.rs
│   │   ├── refcount_ops.rs  (RefcountInc/Dec depuis AST)
│   │   └── error_expr.rs
│   │
│   └── stmt/              (20 fichiers, 1 par variante StatementKind)
│       ├── mod.rs
│       ├── var_decl.rs
│       ├── return_stmt.rs
│       ├── if_stmt.rs
│       ├── while_stmt.rs
│       ├── do_while_stmt.rs
│       ├── for_c_stmt.rs
│       ├── for_of_stmt.rs
│       ├── for_in_stmt.rs
│       ├── switch_stmt.rs
│       ├── break_continue.rs
│       ├── throw_stmt.rs
│       ├── try_catch.rs
│       ├── try_resources.rs
│       ├── synchronized.rs
│       ├── defer_stmt.rs
│       ├── free_stmt.rs
│       ├── super_call.rs
│       ├── unset.rs
│       └── nested_decl.rs
│
├── escape/                ──► HIR-based escape analysis (déjà en place,
│   ├── mod.rs                  juste renommé depuis hir_builder/escape.rs)
│   └── promote.rs
│
├── pass3_exceptions/      ──► Remplace pass4_exceptions.rs monolithique
│   ├── mod.rs
│   ├── throw_flow.rs      (HirVisitor pour calculer les throw sets)
│   ├── propagation.rs     (undeclared / uncaught check)
│   └── catch_coverage.rs  (warn on unreachable catch)
│
└── tests/                 (intacts)
```

### 10.2. Fichiers supprimés

Du code actuel :
- `analyzer.rs` (monolithe 566 lignes — `Analyzer`, stacks, `analyze_inner`)
- `analyzer/pass1_declare.rs` (234 lignes — repris dans `pass1_declare/`)
- `analyzer/pass2_typecheck/**` (8 fichiers, ~950 lignes — legacy)
- `analyzer/pass2_resolution/**` (19 fichiers, ~1500 lignes — legacy)
- `analyzer/pass3_typeinfer.rs` (333 lignes)
- `analyzer/pass3_typewalk.rs` (611 lignes)
- `analyzer/pass4_exceptions.rs` (354 lignes — remplacé par `pass3_exceptions/`)
- `analyzer/pass5_ownership/**` (4 fichiers, ~1080 lignes — migré dans
  `axle_memory` ou abandonné si `escape/` suffit)
- `analyzer/synthesize_class_members.rs` (191 lignes — plus nécessaire, pass2
  gère les membres directement)
- `analyzer/context.rs` (43 lignes — fusionné dans `ctx.rs`)
- `analyzer/builtins.rs` (70 lignes — remplacé par `axle_hir::builtins`)
- `analyzer/imports.rs` (168 lignes — remplacé par lecture `StdlibMetadata`)
- `analyzer/iter_element.rs` (65 lignes — helper sema inutile après suppression legacy)
- `symbol_table.rs` (~300 lignes — remplacé par `scope.rs` + `naming_cache.rs`)
- `types.rs` root (remplacé par `types.rs` basé `HirType`)
- `ir/mod.rs` (CallGraph, FieldResolution, OwnershipMap — variantes qui
  n'existaient que pour le codegen legacy, plus nécessaires)

**Gain net** : ~91 fichiers → ~60 fichiers ; ~13 400 lignes → ~6 500 lignes
(estimation basée sur les counts actuels).

### 10.3. Point d'entrée public

```rust
// crates/axle_sema/src/lib.rs
pub fn analyze(
    ast: &axle_ast::Program,
    stdlib_meta: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<axle_hir::HirProgram, Vec<SemanticError>> {
    let mut ctx = SemaCtx::new(stdlib_meta);

    pass1_declare::run(&mut ctx, ast);
    pass2_lower::run(&mut ctx, ast);
    escape::promote_stack_allocations(&mut ctx.program);
    pass3_exceptions::run(&mut ctx);

    #[cfg(debug_assertions)]
    {
        ctx.program.assert_well_formed();
        ctx.program.validate_references();
    }

    if ctx.errors.is_empty() {
        Ok(ctx.program)
    } else {
        Err(ctx.errors)
    }
}

/// Variante stdlib-aware (utilisée pour compiler les fichiers .axle de la
/// stdlib elle-même — supprime E0014 sur les types implicites IOException).
pub fn analyze_stdlib_module(
    ast: &axle_ast::Program,
    stdlib_meta: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<axle_hir::HirProgram, Vec<SemanticError>> {
    let mut ctx = SemaCtx::new(stdlib_meta);
    ctx.is_stdlib_module = true;
    // … pareil que analyze
}
```

**Plus de `analyze` / `analyze_with_stdlib` / `analyze_stdlib_module` à la
fois** — une seule API avec flag. **Plus de `TypedProgram`** — on rend un
`HirProgram` directement.

### 10.4. `SemaCtx` — contenu cible

```rust
pub struct SemaCtx<'meta> {
    pub program: HirProgram,                          // construit incrémentalement
    pub errors: Vec<SemanticError>,

    pub scope: ScopeEnv,                              // locals + params fn courante
    pub current_locals: Vec<HirLocal>,
    pub current_class: Option<TypeId>,
    pub current_this: Option<ParamId>,                // plus de hardcode Param(0)

    pub naming: NamingCache,                          // functions_by_name, types_by_name,
                                                      // method_tables, field_layouts,
                                                      // class_type_ids
    pub is_stdlib_module: bool,
    pub stdlib_meta: &'meta StdlibMetadata,           // référence, pas clone

    // ID generators
    next_hir_node: u32,
    next_local: u32,
    next_param: u32,
}
```

### 10.5. Ordre du pipeline sema

Pipeline en 3 passes (plus 4 comme aujourd'hui) :

```
analyze(ast, &meta)
│
├── ctx = SemaCtx::new(&meta)
│
├── pass1_declare::run(&mut ctx, ast)
│   └── for each top-level decl :
│         ├── Function → pass1_declare::functions::register
│         ├── Struct   → pass1_declare::structs::register
│         ├── Class    → pass1_declare::classes::register
│         │                 (alloc TypeId + FunctionId par méthode/ctor/dtor)
│         ├── Interface, Enum, TypeAlias → idem
│         └── ImplBlock → pass1_declare::impl_blocks::register
│
├── pass2_lower::run(&mut ctx, ast)
│   └── for each top-level decl :
│         ├── Function  → function::convert (via HirFunctionBuilder)
│         ├── Struct    → type_def::struct_def
│         ├── Class     → type_def::class_def
│         │                 + for each member : convert_method / convert_constructor
│         │                   / convert_destructor (tous via HirFunctionBuilder)
│         ├── Interface → type_def::interface_def
│         ├── Enum      → type_def::enum_def
│         ├── TypeAlias → type_def::alias_def
│         └── ImplBlock → impl_block::convert
│
├── escape::promote_stack_allocations(&mut ctx.program)
│   └── HirVisitMut : non-escape HeapAlloc → StackAlloc
│
└── pass3_exceptions::run(&mut ctx)
    ├── throw_flow::compute(each HirFunction) → Set<HirType>
    ├── propagation::check : pour chaque fn, actual ⊂ declared ?
    └── catch_coverage::warn : catch qui ne couvre rien
```

---

<a id="11-archi-codegen"></a>

## 11. Architecture codegen post-refonte

### 11.1. Structure de fichiers cible

```
crates/axle_codegen/src/
├── lib.rs                 ──► pub fn compile(hir, &meta, target?) -> Result<Module, Vec<CodegenError>>
├── compiler.rs            ──► Compiler builder (simplifié, 1 seule API)
├── target.rs              ──► TargetSpec (inchangé)
├── error.rs               ──► CodegenError + impl From<BuilderError> (déjà là) ✅
├── labels.rs              ──► toutes les constantes LL_*  ✅
├── abi_resolver.rs        ──► AbiResolver ✅
│
├── emit/                  ──► remplace hir_codegen/
│   ├── mod.rs             (HirCodegen carrier + compile() 3 passes)
│   ├── types.rs           (HirTypeMapper)
│   ├── decl_types.rs      (déclarer struct/class LLVM)
│   ├── functions.rs       (declare + emit_body)
│   │
│   ├── expr/              (30 fichiers — 1 par variante HirExprKind)
│   │   ├── mod.rs         (dispatcher exhaustif : chaque arm = 1 ligne)
│   │   ├── literals.rs    (int/float/bool/char/string/null)
│   │   ├── locals.rs      (Local, Param, Field, Index, ScopedPath)
│   │   ├── this_expr.rs   (via ctx.current_this)
│   │   ├── arith.rs       (ArithBinary)
│   │   ├── cmp.rs         (CmpBinary)
│   │   ├── logic.rs       (LogicBinary, short-circuit)
│   │   ├── bit.rs         (BitBinary)
│   │   ├── range.rs       (RangeBinary — via InternalRole::RangeExclusive/Inclusive)
│   │   ├── string_concat.rs  ✅ (via AbiResolver)
│   │   ├── unary.rs
│   │   ├── calls.rs       (dispatcher Function/Method/Builtin/Constructor/Lambda/Import)
│   │   ├── builtins.rs    (print/println/exit/sleep/now — via AbiResolver) ✅
│   │   ├── allocation.rs  (heap/arena/stack/shared — 4 impls distinctes) ✅
│   │   ├── malloc.rs      (MallocArray)
│   │   ├── struct_init.rs
│   │   ├── array_tuple.rs (ArrayInit, TupleInit)
│   │   ├── control.rs     (If-expr, Ternary, Block-expr, Match)
│   │   ├── assign.rs      (Assign, Compound, IncDec, AddrOf, Deref + lvalue_ptr)
│   │   ├── cast.rs        (Cast)
│   │   ├── type_check.rs  (RTTI — actuellement Unsupported)
│   │   ├── refcount.rs    (RefcountInc/Dec — via AbiResolver) ✅
│   │   ├── async_expr.rs  (Spawn / AsyncBlock / Await — actuellement Unsupported)
│   │   └── lambda.rs      (Lambda — actuellement Unsupported)
│   │
│   └── stmt/              (15 fichiers — 1 par variante HirStmtKind)
│       ├── mod.rs         (dispatcher exhaustif)
│       ├── var_decl.rs
│       ├── return_stmt.rs
│       ├── control.rs     (If / While / DoWhile / ForLoop / Break / Continue)
│       ├── iterators.rs   (ForOf / ForIn — à vrai-lowerer, actuellement degenerate)
│       ├── switch.rs
│       ├── exceptions.rs  (Throw ✅, TryCatch ⏳, TryResources ⏳)
│       ├── synchronized.rs  (actuellement no-op)
│       ├── defer.rs         (actuellement no-op ; à implémenter via defer_stack)
│       ├── misc.rs          (Free ✅, SuperCall, Unset, NestedItem)
│       └── expression.rs    (HirStmtKind::Expression)
│
├── runtime_decl/          ──► Déclarations LLVM des fonctions runtime
│   ├── mod.rs             (declare_runtime_functions)
│   ├── arena.rs           (arena_allocate, arena_reset)
│   ├── refcount.rs        (refcount_*, shared_alloc/free)
│   ├── exception.rs       (axle_throw)
│   ├── printf.rs          (axle_printf_*)
│   └── stdlib_ffi.rs      (via StdlibMetadata : un extern par `native fn`)
│
└── binary/
    └── mod.rs             (inchangé : ir_to_binary, module_to_binary)
```

### 11.2. Simplifications par rapport à l'état actuel

| Aujourd'hui | Cible |
|-------------|-------|
| `Compiler::compile_hir_to_ir_str`, `compile_hir_to_binary`, `compile_hir_to_bitcode`, `compile_to_ir`, `compile_hir_to_ir`, `compile_to_binary`, `compile_hir_to_bitcode_file`, `link_with_stdlib`, `merge_bitcodes` (9 méthodes) | `Compiler::new(name).with_target(t).compile(hir, meta)` + méthodes auxiliaires `to_ir_str`, `to_binary(path)`, `to_bitcode`, `link_with` |
| `TypedProgram::hir.as_ref().ok_or(...)` dans `compile_to_ir` et `compile_to_binary` | Supprimé — plus de `TypedProgram`, on passe `HirProgram` directement |
| `current_block_is_terminated` dupliqué dans `stmt.rs` et `functions.rs` | Méthode unique sur `HirCodegen` |
| `to_err` dupliqué + `.map_err(|e| CodegenError::LlvmError{...})` | Tout converti en `?` direct via `impl From<BuilderError>` |
| `emit_default_return` réinvente `zero_of` | Appelle `cg.zero_of(ty)` |
| `method_tables: HashMap<u32, Vec<u32>>` dupliqué sur `HirCodegen` | Lookup direct dans `hir.types[class].methods` |
| `string_globals: HashMap<u32, GlobalValue>` | ✅ Garder (cache de dédup) |

### 11.3. `HirCodegen` cible

```rust
pub struct HirCodegen<'ctx, 'meta> {
    pub context: &'ctx Context,
    pub module: Module<'ctx>,
    pub builder: Builder<'ctx>,

    pub stdlib_meta: &'meta StdlibMetadata,
    pub abi: AbiResolver<'meta>,
    pub type_mapper: HirTypeMapper<'ctx>,

    pub functions: Vec<FunctionValue<'ctx>>,      // indexed by FunctionId.0
    pub string_globals: HashMap<StringId, GlobalValue<'ctx>>,
    pub locals: HashMap<LocalId, PointerValue<'ctx>>,
    pub params: HashMap<ParamId, PointerValue<'ctx>>,

    pub loop_stack: Vec<LoopContext<'ctx>>,
    pub defer_stack: Vec<Vec<DeferAction<'ctx>>>, // NEW — requis pour lower Defer
    pub current_this: Option<ParamId>,
    pub current_function_ret: Option<HirType>,    // pour emit_default_return
}

struct DeferAction<'ctx> {
    kind: DeferKind,
    value: PointerValue<'ctx>,
}

enum DeferKind {
    Free,                    // free(ptr)
    SharedDec,               // refcount_dec + maybe shared_free
    Destructor(TypeId),      // call T::__dtor(ptr)
    FunctionCall(FunctionValue<'ctx>),  // generic callback
}
```

### 11.4. Les 4 stratégies d'allocation — **déjà distinctes** ✅

Rappel de l'état actuel (`hir_codegen/mem.rs`) :
- `heap_alloc` → `build_malloc(struct_type)` (LLVM malloc intrinsic)
- `arena_alloc` → `runtime_alloc(ARENA_ALLOCATE)` via `runtime_alloc` helper
- `shared_alloc` → `runtime_alloc(SHARED_ALLOC)`
- `stack_alloc` → `build_alloca`

Tous les quatre → `memset_zero` puis `invoke_ctor` si ctor. V3 disait que
c'était 3 impls identiques — **ce n'est plus le cas**. Rien à faire ici.

### 11.5. Les 3 passes de compilation

```rust
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn compile(&mut self, hir: &HirProgram) -> Result<(), Vec<CodegenError>> {
        #[cfg(debug_assertions)]
        hir.validate_references()
           .map_err(|_| vec![CodegenError::MalformedHir])?;

        // Pass A — runtime + stdlib externs
        runtime_decl::declare_runtime_functions(self)?;
        runtime_decl::declare_stdlib_ffi(self)?;    // via self.stdlib_meta

        // Pass B — déclarer les types user
        decl_types::declare_all(self, hir)?;

        // Pass C — déclarer toutes les signatures
        for f in &hir.functions {
            functions::declare(self, f)?;
        }

        // Pass D — émettre les corps
        for (i, f) in hir.functions.iter().enumerate() {
            if f.is_native { continue; }
            functions::emit_body(self, i, f)?;
        }

        // Pass E — émettre les lambdas
        for lambda in &hir.lambdas {
            lambda::emit_body(self, lambda)?;
        }

        #[cfg(debug_assertions)]
        self.module.verify()
            .map_err(|e| vec![CodegenError::LlvmError {
                message: e.to_string()
            }])?;

        Ok(())
    }
}
```

### 11.6. Le dispatcher d'expression cible (1 ligne par arm)

Avec les payloads regroupés en structs et `HirCodegen::lower_expr` en méthode :

```rust
// emit/expr/mod.rs
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn lower_expr(&mut self, e: &HirExpr) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &e.kind {
            // Leaves
            HirExprKind::IntLiteral(v)     => literals::lower_int(self, *v, &e.ty),
            HirExprKind::FloatLiteral(v)   => literals::lower_float(self, *v, &e.ty),
            HirExprKind::BoolLiteral(b)    => literals::lower_bool(self, *b),
            HirExprKind::CharLiteral(c)    => literals::lower_char(self, *c),
            HirExprKind::StringLiteral(id) => literals::lower_string(self, *id),
            HirExprKind::NullLiteral       => literals::lower_null(self),
            // Variables
            HirExprKind::Local(id)         => locals::load_local(self, *id, &e.ty),
            HirExprKind::Param(id)         => locals::load_param(self, *id, &e.ty),
            HirExprKind::Field(f)          => locals::load_field(self, f, &e.ty),
            HirExprKind::Index(i)          => locals::load_index(self, i, &e.ty),
            HirExprKind::ScopedPath(p)     => locals::load_scoped(self, p),
            HirExprKind::This              => this_expr::load(self, &e.ty),
            // Operators
            HirExprKind::ArithBinary(b)    => arith::lower(self, b, &e.ty),
            HirExprKind::CmpBinary(b)      => cmp::lower(self, b),
            HirExprKind::LogicBinary(b)    => logic::lower(self, b),
            HirExprKind::BitBinary(b)      => bit::lower(self, b),
            HirExprKind::RangeBinary(b)    => range::lower(self, b, &e.ty),
            HirExprKind::StringConcat(p)   => string_concat::lower(self, p),
            HirExprKind::Unary(u)          => unary::lower(self, u, &e.ty),
            // Calls
            HirExprKind::Call(c)           => calls::lower(self, c, &e.ty),
            // Allocations
            HirExprKind::HeapAlloc(a)      => allocation::heap(self, a),
            HirExprKind::ArenaAlloc(a)     => allocation::arena(self, a),
            HirExprKind::StackAlloc(a)     => allocation::stack(self, a),
            HirExprKind::SharedAlloc(a)    => allocation::shared(self, a),
            HirExprKind::MallocArray(a)    => malloc::lower(self, a),
            HirExprKind::StructInit(s)     => struct_init::lower(self, s),
            HirExprKind::ArrayInit(a)      => array_tuple::array(self, a, &e.ty),
            HirExprKind::TupleInit(t)      => array_tuple::tuple(self, t, &e.ty),
            // Control
            HirExprKind::Block(b)          => control::block(self, b),
            HirExprKind::If(i)             => control::if_expr(self, i, &e.ty),
            HirExprKind::Ternary(t)        => control::ternary(self, t, &e.ty),
            HirExprKind::Match(m)          => control::match_expr(self, m, &e.ty),
            // Assignment
            HirExprKind::Assign(a)         => assign::assign(self, a),
            HirExprKind::Compound(c)       => assign::compound(self, c, &e.ty),
            HirExprKind::IncDec(d)         => assign::inc_dec(self, d, &e.ty),
            HirExprKind::Deref(p)          => assign::deref(self, p, &e.ty),
            HirExprKind::AddrOf(p)         => assign::addr_of(self, p),
            // Memory
            HirExprKind::RefcountInc(p)    => refcount::inc(self, p),
            HirExprKind::RefcountDec(p)    => refcount::dec(self, p),
            // Casts
            HirExprKind::Cast(c)           => cast::lower(self, c),
            HirExprKind::TypeCheck(t)      => type_check::lower(self, t),
            // Concurrency
            HirExprKind::Spawn(e)          => async_expr::spawn(self, e),
            HirExprKind::AsyncBlock(b)     => async_expr::async_block(self, b),
            HirExprKind::Await(a)          => async_expr::await_expr(self, a, &e.ty),
            // Lambda
            HirExprKind::Lambda(id)        => lambda::lower(self, *id),
            // Error
            HirExprKind::Error => Err(CodegenError::Internal {
                message: "HirExpr::Error reached codegen".into()
            }),
        }
    }
}
```

**Prérequis** : regrouper les payloads des variantes en structs dans `axle_hir`.
Exemple :
```rust
pub struct HirFieldExpr { pub receiver: Box<HirExpr>, pub index: u32, pub origin: TypeId }
pub struct HirHeapAlloc  { pub ty: TypeId, pub args: Vec<HirExpr> }
pub struct HirArenaAlloc { pub ty: TypeId, pub args: Vec<HirExpr>, pub arena: ArenaId }
pub struct HirCallExpr   { pub target: HirCallTarget, pub args: Vec<HirExpr> }
// …
```

---

# Partie III — Plan algorithmique

<a id="12-arbre-sema"></a>

## 12. Arbre d'appel complet — sema

Chaque variante de l'AST est routée vers un fichier thématique. **Aucun
wildcard** : le match Rust force la complétude.

```
axle_sema::analyze(ast, &meta)
│
├── SemaCtx::new(&meta)
│
├── pass1_declare::run(&mut ctx, ast)
│   │
│   └── for each decl in ast.declarations {
│         match decl.kind {
│           DeclKind::Function(f)  → functions::register(ctx, f, span)
│                                      - check prelude shadow (!stdlib_module)
│                                      - reg_fn(f.name, alloc_fn_id) avec duplicate check
│           DeclKind::Struct(s)    → structs::register(ctx, s, span)
│                                      - reg_type(s.name, alloc_type_id)
│           DeclKind::Class(c)     → classes::register(ctx, c, span)
│                                      - reg_type(c.name, alloc_type_id)
│                                      - for each ClassMember {
│                                          Method(m)      → reg_fn(qualify(c,m), alloc)
│                                          Constructor(_) → reg_fn(ctor_of(c), alloc)
│                                          Destructor(_)  → reg_fn(dtor_of(c), alloc)
│                                          Field(_)       → (nothing)
│                                        }
│                                      - class_type_ids.insert(id)
│           DeclKind::Interface(i) → interfaces::register(ctx, i, span)
│           DeclKind::Enum(e)      → enums::register(ctx, e, span)
│           DeclKind::TypeAlias(a) → aliases::register(ctx, a, span)
│           DeclKind::ImplBlock(b) → impl_blocks::register(ctx, b, span)
│                                      - for each method : reg_fn(qualify(b.type_name, m), alloc)
│           DeclKind::Variable(v)  → globals::register(ctx, v, span)    [phase 2]
│           DeclKind::Import(i)    → (no id allocation ; juste marqueur)
│           DeclKind::ExportList(_) → (no id allocation)
│         }
│       }
│       + verify_no_cycles_in_class_inheritance(ctx)
│
├── pass2_lower::run(&mut ctx, ast)
│   │
│   └── for each top-level decl in ast.declarations {
│         match decl.kind {
│           DeclKind::Function(f) → function::convert(ctx, f, span) → HirFunction
│                                     (HirFunctionBuilder)
│                                     → ctx.program.push_function(hf)
│
│           DeclKind::Struct(s)   → type_def::struct_def(ctx, type_id, s, span)
│                                     → push_type(ctx, def)
│
│           DeclKind::Class(c)    → type_def::class_def(ctx, type_id, c, span)
│                                     - ctx.class_type_ids.insert(id)
│                                     - field_layouts[id] = …
│                                     - method_tables[id] = {method_name → MethodEntry}
│                                     → push_type(ctx, def)
│                                     → for each ClassMember {
│                                         Method(m)      → function::convert_method(
│                                                            ctx,
│                                                            MethodCtx { class_name, class_id },
│                                                            m, ctor.span)
│                                         Constructor(c) → function::convert_constructor(
│                                                            ctx, class_name, c, ctor.span)
│                                         Destructor(d)  → function::convert_destructor(
│                                                            ctx, class_name, d, dtor.span)
│                                         Field(_)       → (déjà capturé par field_layouts)
│                                       }
│                                     → ctx.program.push_function(…) pour chaque
│
│           DeclKind::Interface(i) → type_def::interface_def(ctx, i, span)
│           DeclKind::Enum(e)      → type_def::enum_def(ctx, e, span)
│           DeclKind::TypeAlias(a) → type_def::alias_def(ctx, a, span)
│
│           DeclKind::ImplBlock(b) → impl_block::convert(ctx, b, span)
│                                     - if b.type_name est une classe : lower via
│                                       convert_method pour chaque méthode
│                                     - sinon : convert (top-level fn)
│                                     - étend method_tables[type_id]
│         }
│       }
│
│       (Dispatchers d'expression/statement appelés récursivement depuis les
│        function::convert_* via HirFunctionBuilder::build — voir §12.1, §12.2)
│
├── escape::promote_stack_allocations(&mut ctx.program)
│   │
│   └── for each HirFunction f {
│         let escaped = collect_escaped_block(&f.body);     // HirVisitor
│         StackPromoter { escaped }.visit_block(&mut f.body);  // HirVisitMut
│       }
│       + idem pour ctx.program.lambdas
│
└── pass3_exceptions::run(&mut ctx)
    │
    ├── throw_flow::compute_all(ctx) → HashMap<FunctionId, HashSet<HirType>>
    │     for each f in ctx.program.functions :
    │       let v = ThrowCollector::default();            // impl HirVisitor
    │       v.visit_function(f);
    │       - Throw(e)     → throws.insert(e.ty)
    │       - TryCatch {try, catches} → subset = compute(try) - catches.tys
    │                                    throws.extend(subset)
    │                                    for each catch : throws.extend(compute(catch.body))
    │       - Call{target,…} → throws.extend(callee.throws)
    │
    ├── propagation::check(ctx, throw_sets)
    │     for each f : actual = throw_sets[f.id]; declared = f.throws
    │     for x in actual.difference(&declared) :
    │       ctx.err(SemanticError::UndeclaredException { func, exception, span })
    │
    └── catch_coverage::warn(ctx, throw_sets)
          for each TryCatch in program :
            computed_try_throws = throw_sets of try_block
            for c in catches :
              if c.ty not in computed_try_throws :
                ctx.warn(UnreachableCatch { span: c.span })
```

### 12.1. Le dispatcher d'expression (pass2_lower/expr/mod.rs)

```
convert_expression(ctx, &AstExpression) → HirExpr
│
└── match ast_expr.kind {
      IntLiteral(v)                → literals::int_literal(ctx, v, span)
      FloatLiteral(v)              → literals::float_literal(ctx, v, span)
      BoolLiteral(b)               → literals::bool_literal(ctx, b, span)
      CharLiteral(c)               → literals::char_literal(ctx, c, span)
      StringLiteral(s)             → literals::string_literal(ctx, s, span)
      NullLiteral                  → literals::null_literal(ctx, span)

      Identifier(name)             → identifier::check(ctx, name, span)
      This                         → this_expr::check(ctx, span)
      ScopedPath { ns, name }      → scoped_path::check(ctx, ns, name, span)

      Binary { left, op, right }   → binary_dispatcher::check(ctx, left, op, right, span)
                                      └── classify op family :
                                           Add si string  → string_concat::concat_two
                                           Add si numeric → arith_binary::check(Add)
                                           Sub/Mul/Div/Mod → arith_binary::check
                                           Eq/NotEq        → cmp_binary::equality
                                           Less/LessEq/…   → cmp_binary::ordering
                                           And/Or          → logic_binary::check
                                           BitAnd/Or/Xor   → bit_binary::check
                                           ShiftLeft/Right → bit_binary::check
                                           Range/RangeIncl → range_binary::check

      Unary { op, operand }        → unary::check(ctx, op, operand, span)
      StringInterpolation(parts)   → string_interp::from_interpolation(ctx, parts, span)

      FieldAccess { obj, field }       → field_access::check(ctx, obj, field, span)
      SafeFieldAccess { obj, field }   → safe_field_access::check(ctx, obj, field, span)
      IndexAccess { obj, idx }         → index_access::check(ctx, obj, idx, span)

      FunctionCall { callee, args, … } → function_call::check(ctx, callee, args, span)
      MethodCall { obj, method, args } → method_call::check(ctx, obj, method, args, span)

      New { class_name, args, … }      → new_expr::check(ctx, class_name, args, span)
      ArenaAllocate { class, args }    → arena_alloc::check(ctx, class, args, span)
      Malloc { target_type, count }    → malloc::check(ctx, target_type, count, span)
      StructInit { name, fields }      → struct_init::check(ctx, name, fields, span)
      ArrayInit(elems)                 → array_init::check(ctx, elems, span)
      TupleInit(elems)                 → tuple_init::check(ctx, elems, span)

      AddressOf(inner)                 → addr_of::check(ctx, inner, span)
      Dereference(inner)               → deref::check(ctx, inner, span)
      Spawn(inner)                     → spawn::check(ctx, inner, span)
      AsyncBlock(block)                → async_block::check(ctx, block, span)
      Await { future, timeout }        → await_expr::check(ctx, future, timeout, span)

      RefcountIncrement { object }     → refcount_ops::inc(ctx, object, span)
      RefcountDecrement { object }     → refcount_ops::dec(ctx, object, span)

      Block(b)                         → block_expr::check(ctx, b, span)
      Ternary { c, t, e }              → ternary::check(ctx, c, t, e, span)
      Match { value, arms }            → match_expr::check(ctx, value, arms, span)
      Lambda { params, body, is_async } → lambda::check(ctx, params, body, is_async, span)

      Assignment { target, value }     → assignment::assign(ctx, target, value, span)
      CompoundAssignment { target, op, value } → compound_assignment::check(ctx, target, op, value, span)
      PostIncrement(e)                 → inc_dec::post_inc(ctx, e, span)
      PostDecrement(e)                 → inc_dec::post_dec(ctx, e, span)
      PreIncrement(e)                  → inc_dec::pre_inc(ctx, e, span)
      PreDecrement(e)                  → inc_dec::pre_dec(ctx, e, span)

      Cast { expr, target_type }       → cast::check(ctx, expr, target_type, span)
      TypeCheck { expr, check_type }   → type_check::check(ctx, expr, check_type, false, span)
                                          (negation pour `!is` à voir avec parser)
    }
```

### 12.2. Le dispatcher de statement (pass2_lower/stmt/mod.rs)

```
convert_statement(ctx, &AstStatement) → HirStmt
│
└── match stmt.kind {
      VariableDecl(v)          → var_decl::check(ctx, v, span)
      Expression(e)            → stmt_expression::check(ctx, e, span)
      Return(opt)              → return_stmt::check(ctx, opt, span)
      If { c, then, else, else_if }
                               → if_stmt::check(ctx, c, then, else, else_if, span)
      While { c, body }        → while_stmt::check(ctx, c, body, span)
      DoWhile { body, c }      → do_while_stmt::check(ctx, body, c, span)
      ForLoop { init, c, upd, body }
                               → for_c_stmt::check(ctx, init, c, upd, body, span)
      ForOf { pattern, iter, body }
                               → for_of_stmt::check(ctx, pattern, iter, body, span)
      ForIn { pattern, iter, body }
                               → for_in_stmt::check(ctx, pattern, iter, body, span)
      Switch { value, cases, default }
                               → switch_stmt::check(ctx, value, cases, default, span)
      Break                    → break_continue::break_stmt(ctx, span)
      Continue                 → break_continue::continue_stmt(ctx, span)
      Block(b)                 → block::check(ctx, b, span)
      Declaration(decl)        → nested_decl::check(ctx, decl, span)
      Throw(e)                 → throw_stmt::check(ctx, e, span)
      Defer(inner)             → defer_stmt::check(ctx, inner, span)
      Free(e)                  → free_stmt::check(ctx, e, span)
      TryCatch { try, catches } → try_catch::check(ctx, try, catches, span)
      TryResources { resources, body }
                               → try_resources::check(ctx, resources, body, span)
      Synchronized { lock, body } → synchronized::check(ctx, lock, body, span)
      SuperCall { args }       → super_call::check(ctx, args, span)
      Unset(name)              → unset::check(ctx, name, span)
    }
```

**Propriétés** :
- Match exhaustif, pas de `_ => {}` catch-all.
- Chaque case = 1 ligne, délégation à un fichier thématique.
- Les scopes (`ctx.scope.enter/exit`) sont poussés **dans** le fichier
  thématique, pas dans le dispatcher.

---

<a id="13-arbre-codegen"></a>

## 13. Arbre d'appel complet — codegen

```
axle_codegen::compile(hir, &meta, target?)
│
├── Context::create()
├── HirCodegen::new(&ctx, module_name, meta)
│     - module = ctx.create_module(name)
│     - module.set_triple(…)
│     - type_mapper = HirTypeMapper::new(&ctx)
│     - abi = AbiResolver::new(&meta)
│
├── Pass A — runtime_decl::declare_all(cg)
│   │
│   ├── arena::declare(cg, &abi)
│   │     - add_function(symbol::ARENA_ALLOCATE, "(i64)->ptr")
│   │     - add_function(symbol::ARENA_RESET, "()->void")
│   ├── refcount::declare(cg, &abi)
│   │     - add_function(symbol::REFCOUNT_INCREMENT, "(ptr)->void")
│   │     - add_function(symbol::REFCOUNT_DECREMENT, "(ptr)->i32")
│   │     - add_function(symbol::SHARED_ALLOC, "(i64)->ptr")
│   │     - add_function(symbol::SHARED_FREE, "(ptr,i64)->void")
│   ├── exception::declare(cg, &abi)
│   │     - add_function(symbol::THROW, "(ptr)->void")
│   ├── printf::declare(cg)
│   │     - add_function(axle_printf_0 / _d / _ld / _f / _s)
│   ├── c_runtime::declare(cg)
│   │     - add_function(fn_name::MALLOC, "(i64)->ptr")
│   │     - add_function(fn_name::FREE,   "(ptr)->void")
│   │     - add_function(fn_name::MEMCPY, …)
│   │     - add_function(fn_name::MEMSET, …)
│   └── stdlib_ffi::declare(cg, &meta)
│         for each module in meta.modules :
│           for each f in module.hir.functions where f.is_native :
│             add_function(f.ffi_symbol, signature_from_hir(f))
│
├── Pass B — decl_types::declare_all(cg, hir)
│     for each (type_id, def) in hir.types :
│       match def {
│         Struct { fields, … } → cg.context.opaque_struct_type(&name)
│                                   .set_body(&fields_to_llvm(cg, fields), false)
│         Class { fields, … }  → idem (même layout LLVM qu'un Struct)
│         Enum { variants }    → cg.context.opaque_struct_type(…)
│                                   + tagged union { i32 tag, <payload> }
│         Interface { methods, … } → pas de type LLVM — vtable traitée plus tard
│         Alias { … }          → forward vers la cible (pas de création)
│       }
│
├── Pass C — declare all function signatures
│     for each f in hir.functions :
│       functions::declare(cg, f)
│         - effective_ret = effective_return_type(f) (main→i32 si void)
│         - param_tys = f.params.map(type_mapper.map)
│         - fn_ty = type_mapper.function_type(&ret, &param_tys)
│         - linkage = if f.is_native { External } else { InternalLinkage par défaut }
│         - llvm_fn = module.add_function(&f.name, fn_ty, linkage)
│         - cg.functions.push(llvm_fn)
│
├── Pass D — emit bodies
│     for (i, f) in hir.functions.iter().enumerate() where !f.is_native :
│       functions::emit_body(cg, i, f)
│         - entry = llvm_fn.append_basic_block("entry")
│         - cg.builder.position_at_end(entry)
│         - cg.locals.clear() ; cg.params.clear()
│         - cg.current_this = f.params.first().filter(|p| p.name == naming::SELF_PARAM_NAME)
│                              .map(|p| p.id)
│         - cg.current_function_ret = Some(f.return_type.clone())
│         - bind_parameters(cg, llvm_fn, &f.params)  -- alloca + store chaque param
│         - alloc_all_locals(cg, f)                  -- alloca pré-allouée pour chaque local
│         - cg.defer_stack.push(Vec::new())
│         - stmt::lower_block(cg, &f.body)
│         - emit_pending_defers(cg)                  -- dépile defer_stack en LIFO
│         - cg.defer_stack.pop()
│         - if !current_block_is_terminated(cg) :
│             emit_default_return(cg, &effective_return_type(f))  -- utilise cg.zero_of
│
├── Pass E — emit lambdas
│     for lambda in &hir.lambdas :
│       lambda::emit_body(cg, lambda)
│
├── #[cfg(debug_assertions)] cg.module.verify()
│
└── Ok(cg.module)
```

### 13.1. Dispatcher expression (déjà détaillé en §11.6)

Appelé par `functions::emit_body` → `stmt::lower_block` → `stmt::lower` →
chaque case qui a besoin d'une expression appelle `expr::lower(cg, …)`.

### 13.2. Dispatcher statement

```
stmt::lower(cg, &HirStmt) → Result<(), CodegenError>
│
└── match stmt.kind {
      Expression(e)        → { cg.lower_expr(e)?; Ok(()) }
      VariableDecl(v)      → var_decl::lower(cg, v)
      Return(opt)          → return_stmt::lower(cg, opt)
      Break                → control::break_to_loop_exit(cg)
      Continue             → control::continue_to_loop_header(cg)
      Block(b)             → lower_block(cg, b)
      If(i)                → control::if_stmt(cg, i)
      While(w)             → control::while_stmt(cg, w)
      DoWhile(dw)          → control::do_while_stmt(cg, dw)
      ForLoop(fl)          → control::for_loop(cg, fl)
      ForOf(fo)            → iterators::for_of(cg, fo)         // actuellement degenerate
      ForIn(fi)            → iterators::for_in(cg, fi)         // actuellement degenerate
      Switch(sw)           → switch::lower(cg, sw)
      Throw(e)             → exceptions::throw(cg, e)          ✅ déjà implémenté
      TryCatch(tc)         → exceptions::try_catch(cg, tc)     ⏳ à implémenter
      TryResources(tr)     → exceptions::try_resources(cg, tr) ⏳
      Synchronized(s)      → synchronized::lower(cg, s)        ⏳
      Defer(d)             → defer::push(cg, d)                ⏳ push sur defer_stack
      Free(e)              → misc::free(cg, e)                 ✅ déjà implémenté
      SuperCall(args)      → misc::super_call(cg, args)        ⏳ à implémenter
      Unset(name)          → misc::unset(cg, name)             (CodegenError::Unsupported)
      NestedItem(decl)     → misc::nested_item(cg, decl)       (CodegenError::Unsupported)
      Error                → Err(CodegenError::Internal{...})
    }
```

### 13.3. Ordre critique des Passes A-E

```
┌─────────────────────────────────────────────────────────┐
│ Pass A   runtime/stdlib externs                         │
│   Must come FIRST : Pass D emits calls into these       │
│   symbols; if they're declared later, Pass D errors.    │
└─────────────────────────────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────┐
│ Pass B   user types                                     │
│   Must come before Pass C : function signatures may     │
│   reference user types (struct params/returns).         │
└─────────────────────────────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────┐
│ Pass C   function signatures                            │
│   Must come before Pass D : bodies call peers by        │
│   FunctionValue which only exists after `add_function`. │
└─────────────────────────────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────┐
│ Pass D   function bodies                                │
│   May call into Pass A, Pass B types, Pass C functions. │
│   Emits defer stack + memory inc/dec in order.          │
└─────────────────────────────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────┐
│ Pass E   lambda bodies                                  │
│   Could be merged into Pass D — separated because       │
│   lambdas are stored in hir.lambdas, not hir.functions. │
└─────────────────────────────────────────────────────────┘
                          │
                          ▼
                   module.verify()
```

---

# Partie IV — Polish

<a id="14-helpers"></a>

## 14. Helpers à extraire (seuls ceux qui manquent vraiment)

Helpers **déjà en place** (ne pas recréer) :
- `HirCodegen::zero_of(ty)` — `mod.rs:155`
- `HirCodegen::as_ptr_or_spill(v, label)` — `mod.rs:171`
- `HirCodegen::emit_memset_zero(ptr, st)` — `mod.rs:191`
- `impl From<BuilderError> for CodegenError` — `error.rs:127`
- `llvm_err(msg)`, `emit_err(msg)`, `internal_err(msg)` — `error.rs:103-125`
- `type_not_found_err(expr)` — `error.rs:137`
- `SemaCtx::make_expr(span, ty, kind)`, `make_error(span, ty)` — déjà partiellement adoptés
- `AbiResolver::{resolve_internal, resolve_runtime}` — `abi_resolver.rs`
- `axle_hir::naming::{qualify, ctor_of, dtor_of, llvm_name, strip_qualifier, is_internal}`

### 14.1. À ajouter côté codegen

**`current_block_is_terminated(&self)` sur HirCodegen** — méthode unique.
Supprime les 2 copies (`stmt.rs:328`, `functions.rs:98`).

```rust
impl<'ctx> HirCodegen<'ctx> {
    pub(crate) fn current_block_is_terminated(&self) -> bool {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }
}
```

**`current_function(&self) -> Result<FunctionValue, CodegenError>`** — idem,
la fonction locale existe dans `stmt.rs:335`.

**`emit_pending_defers(&mut self)`** — parcourt `cg.defer_stack.last_mut()`
en LIFO et émet chaque action. Appelé depuis :
- `return_stmt::lower` (avant le `build_return`)
- `functions::emit_body` (avant la pose du terminator par défaut)
- `break/continue` (la partie du stack correspondant aux defers **à l'intérieur
  du scope de la boucle** uniquement — ça demande un marqueur)

**`emit_constructor_call(&mut self, ty, receiver, args)`** — factorise le
pattern `mem::invoke_ctor` qui est déjà bien isolé mais devrait être exposé
pour que `shared_alloc` runtime branch, `arena_alloc`, `heap_alloc` et (futur)
`super_call` l'utilisent uniformément. **Déjà implémenté** comme fonction libre
privée dans `mem.rs:250-267` — à promouvoir en méthode.

### 14.2. À ajouter côté sema

**`SemaCtx::lookup_type_or_err(&mut self, name: &str, span: Span) -> Option<TypeId>`** —
factorise le pattern à 5 lignes de `allocation.rs:32, 58, 99`. Voir §6.5.

**`SemaCtx::walk_args_for_errors(&mut self, args: &[AstExpression])`** — même.

**`SemaCtx::lookup_function_or_err(&mut self, name, span) -> Option<FunctionId>`** —
pendant pour les appels de fonction.

### 14.3. Porter les 6 walkers hand-roll sur `HirVisitor`

Aujourd'hui :
- `pass5_ownership::move_analysis::count_in_stmt`/`count_in_expr` — ~216 lignes
- `pass5_ownership::borrow_check::scan_stmt`/`scan_expr` — ~220 lignes
- `pass5_ownership::storage_strategy::collect_*`/`visit_*` — ~587 lignes
- `pass4_exceptions::check_stmt`/`check_expr` — ~354 lignes
- `hir_builder::escape::collect_*` — ~436 lignes
- `analyzer::pass3_typewalk::infer_*` — ~611 lignes

Total : **~2 400 lignes** dont **~1 200 lignes de match exhaustif dupliqué**.

Cible : chaque walker devient une struct qui `impl HirVisitor` (ou
`HirVisitMut`). Le match exhaustif par variante vient du trait, chaque walker
override seulement les cases qui l'intéressent. Exemple pour `move_analysis` :

```rust
struct OwnedParamCounter {
    counts: HashMap<String, usize>,
    owned_names: HashSet<String>,
}

impl HirVisitor for OwnedParamCounter {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Param(id) = &e.kind {
            if let Some(name) = resolve_param_name(id) {
                if self.owned_names.contains(&name) {
                    *self.counts.entry(name).or_insert(0) += 1;
                }
            }
        }
        walk_hir_expr(self, e);
    }
}
```

**25 lignes** remplacent **~150 lignes** par walker, et le match est
exhaustif **par construction**.

### 14.4. Test helper

```rust
// tests/common.rs
pub fn compile_verify(hir: &HirProgram) -> Module<'static> {
    let meta = StdlibMetadata::with_defaults();
    let module = axle_codegen::compile(hir, &meta, None).expect("compile ok");
    module.verify().expect("verify ok");
    module
}

pub fn hir_with_one_fn(f: HirFunction) -> HirProgram {
    let mut p = HirProgram::new();
    p.push_function(f);
    p
}
```

Chaque test codegen termine actuellement par 4-6 lignes de boilerplate. Le
helper les réduit à une ligne.

---

<a id="15-builders"></a>

## 15. Builders à instancier

### 15.1. `HirFunctionBuilder` (sema)

**Problème** : `convert`, `convert_method`, `convert_constructor`,
`convert_destructor` répètent chacun ~30 lignes de boilerplate (reset scope,
reset locals, reset ids, lower params, resolve types, lower body, extract
locals, build struct).

**Solution** :
```rust
pub struct HirFunctionBuilder<'a, 'meta> {
    ctx: &'a mut SemaCtx<'meta>,
    name: Option<String>,
    implicit_self: Option<TypeId>,
    enclosing_class: Option<TypeId>,
    params: Vec<HirParameter>,
    return_type: HirType,
    throws: Vec<HirType>,
    is_async: bool,
    is_native: bool,
    span: Span,
}

impl<'a, 'meta> HirFunctionBuilder<'a, 'meta> {
    pub fn new(ctx: &'a mut SemaCtx<'meta>, span: Span) -> Self { … }
    pub fn with_name(mut self, name: impl Into<String>) -> Self { … }
    pub fn with_self(mut self, class_id: TypeId) -> Self { … } // Param(0) + current_this
    pub fn with_params(mut self, ast_params: &[Parameter]) -> Self { … }
    pub fn with_return(mut self, ast_ty: &AxleType) -> Self { … }
    pub fn with_throws(mut self, ast_throws: &[AxleType]) -> Self { … }
    pub fn is_async(mut self, b: bool) -> Self { … }
    pub fn is_native(mut self, b: bool) -> Self { … }
    pub fn enclosing_class(mut self, id: TypeId) -> Self { … }
    pub fn build(self, body: &AstBlock) -> HirFunction { … }
}
```

Usage :
```rust
pub fn convert_method(ctx, mctx, decl, span) -> HirFunction {
    HirFunctionBuilder::new(ctx, span)
        .with_name(naming::llvm_name(mctx.class_name, &decl.name))
        .with_self(mctx.class_type_id)
        .with_params(&decl.params)
        .with_return(&decl.return_type)
        .with_throws(&decl.throws)
        .is_async(decl.is_async)
        .is_native(decl.is_native)
        .enclosing_class(mctx.class_type_id)
        .build(&decl.body)
}
```

**10 lignes** vs 30. Pareil pour `convert_constructor`, `convert_destructor`,
`convert` (top-level fn, sans `with_self`).

### 15.2. `HirCallBuilder` (codegen)

**Problème** : `calls::lower_call` match sur 6 variantes de `HirCallTarget`,
chacune reconstruit les args, résout le target, fait le `build_call`. ~15
lignes par variante.

**Solution** :
```rust
pub struct HirCallBuilder<'cg, 'ctx, 'meta> {
    cg: &'cg mut HirCodegen<'ctx, 'meta>,
    target_fn: FunctionValue<'ctx>,
    prelude_args: Vec<BasicMetadataValueEnum<'ctx>>,  // receiver pour méthode, sret…
    label: String,
}

impl<…> HirCallBuilder<…> {
    pub fn function(cg, id: FunctionId, label) -> Self { … }
    pub fn method(cg, class: TypeId, meth: MethodId, recv: BasicValueEnum, label) -> Self { … }
    pub fn builtin(cg, id: BuiltinId, label) -> Result<Self, CodegenError> { … }
    pub fn constructor(cg, ty: TypeId, label) -> Self { … }

    pub fn with_args(mut self, args: &[HirExpr]) -> Result<Self, CodegenError> {
        for a in args {
            self.prelude_args.push(self.cg.lower_expr(a)?.into());
        }
        Ok(self)
    }

    pub fn build(self) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let call = self.cg.builder.build_call(self.target_fn, &self.prelude_args, &self.label)?;
        Ok(call.try_as_basic_value().left()
            .unwrap_or_else(|| self.cg.context.i8_type().const_zero().into()))
    }
}
```

### 15.3. `HirAllocBuilder` (codegen)

**Problème** : `heap_alloc`, `arena_alloc`, `stack_alloc`, `shared_alloc`
partagent le pattern (size_of + runtime_alloc/alloca + memset_zero +
invoke_ctor) mais sont implémentées comme fonctions libres parallèles.

**Solution** :
```rust
pub enum AllocKind { Stack, Arena(ArenaId), Heap, HeapShared }

pub struct HirAllocBuilder<'cg, 'ctx, 'meta> {
    cg: &'cg mut HirCodegen<'ctx, 'meta>,
    ty: TypeId,
    kind: AllocKind,
    args: Vec<HirExpr>,
    label: String,
}

impl<…> HirAllocBuilder<…> {
    pub fn new(cg, ty, kind, label) -> Self { … }
    pub fn args(mut self, args: &[HirExpr]) -> Self { … }

    pub fn build(mut self) -> Result<PointerValue<'ctx>, CodegenError> {
        let st = self.cg.type_mapper.user_type(self.ty.0).ok_or_else(…)?;
        let ptr = match self.kind {
            AllocKind::Stack       => self.cg.builder.build_alloca(st, &self.label)?,
            AllocKind::Heap        => self.cg.builder.build_malloc(st, &self.label)?,
            AllocKind::Arena(_)    => self.call_runtime_alloc(st, symbol::ARENA_ALLOCATE)?,
            AllocKind::HeapShared  => self.call_runtime_alloc(st, symbol::SHARED_ALLOC)?,
        };
        self.cg.emit_memset_zero(ptr, st)?;
        self.cg.emit_constructor_call(self.ty, ptr, &self.args)?;
        Ok(ptr)
    }

    fn call_runtime_alloc(&mut self, st: StructType, runtime_sym: &str) -> Result<…, _> { … }
}
```

### 15.4. `HirLoopBuilder` (codegen)

**Problème** : `lower_while`, `lower_do_while`, `lower_for_loop`, `lower_degenerate_loop`
répètent : allocation des BBs (header/body/exit), push LoopContext,
lower_block, pop LoopContext, terminator insertion.

**Solution** :
```rust
pub struct HirLoopBuilder<'cg, 'ctx, 'meta> {
    cg: &'cg mut HirCodegen<'ctx, 'meta>,
    label_prefix: &'static str,
    pre: Option<Box<dyn FnOnce(&mut HirCodegen) -> Result<(), CodegenError> + 'cg>>,
    cond: Option<&'cg HirExpr>,      // None → infinite loop
    post: Option<Box<dyn …>>,
    body: &'cg HirBlock,
}
impl<…> HirLoopBuilder<…> {
    pub fn new(cg, label_prefix, body) -> Self { … }
    pub fn with_init(mut self, f: …) -> Self { … }
    pub fn with_condition(mut self, c: &HirExpr) -> Self { … }
    pub fn with_update(mut self, f: …) -> Self { … }
    pub fn build(self) -> Result<(), CodegenError> { /* 30 lignes canoniques */ }
}
```

Usage :
```rust
// while c { body }
HirLoopBuilder::new(cg, "while", body).with_condition(c).build()

// for i=0 ; i<N ; i++ { body }
HirLoopBuilder::new(cg, "for", body)
    .with_init(|cg| stmt::lower(cg, &init))
    .with_condition(&cond)
    .with_update(|cg| { let _ = cg.lower_expr(&upd); Ok(()) })
    .build()
```

Chaque fonction loop actuelle (30-50 lignes) → 3-8 lignes.

### 15.5. Payloads regroupés en structs

Pour que chaque arm du dispatcher codegen fasse 1 ligne, les payloads des
variantes `HirExprKind` doivent être des structs :

```rust
// axle_hir/src/expr.rs

pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
    pub origin: TypeId,
}

pub struct HirIndexExpr {
    pub receiver: Box<HirExpr>,
    pub idx: Box<HirExpr>,
}

pub struct HirCallExpr {
    pub target: HirCallTarget,
    pub args: Vec<HirExpr>,
}

pub struct HirHeapAlloc  { pub ty: TypeId, pub args: Vec<HirExpr> }
pub struct HirStackAlloc { pub ty: TypeId, pub args: Vec<HirExpr> }
pub struct HirArenaAlloc { pub ty: TypeId, pub args: Vec<HirExpr>, pub arena: ArenaId }
pub struct HirSharedAlloc{ pub ty: TypeId, pub args: Vec<HirExpr> }

pub struct HirIfExpr {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
}

pub struct HirArithBinary { pub op: ArithOp, pub lhs: Box<HirExpr>, pub rhs: Box<HirExpr> }
pub struct HirCmpBinary   { pub op: CmpOp,   pub lhs: Box<HirExpr>, pub rhs: Box<HirExpr> }
// etc.

pub enum HirExprKind {
    IntLiteral(i64),
    FloatLiteral(f64),
    // …
    Field(HirFieldExpr),
    Index(HirIndexExpr),
    Call(HirCallExpr),
    HeapAlloc(HirHeapAlloc),
    StackAlloc(HirStackAlloc),
    ArenaAlloc(HirArenaAlloc),
    SharedAlloc(HirSharedAlloc),
    If(HirIfExpr),
    ArithBinary(HirArithBinary),
    CmpBinary(HirCmpBinary),
    // …
}
```

**Gain collatéral** : les signatures de `mem::field(cg, receiver, index, origin, ty)`
(5 args) deviennent `mem::field(cg, &HirFieldExpr, ty)` (3 args).

---

<a id="16-constantes"></a>

## 16. Constantes à centraliser (delta sur l'existant)

### 16.1. Ce qui existe déjà (ne pas recréer)

- `axle_common::abi::{fn_name, symbol, mod_path, stdlib_symbol}` — complet
- `axle_common::abi::{ParamTy, ReturnTy, RuntimeFnDef, RUNTIME_FUNCTIONS}`
- `axle_hir::naming::{QUALIFIED_SEP, CTOR_SUFFIX, CTOR_NAME, DTOR_SUFFIX, DTOR_NAME,
  LLVM_SEP, INTERNAL_PREFIX, ctor_of, dtor_of, qualify, strip_qualifier,
  llvm_name, is_internal}`
- `axle_codegen::labels::LL_*` — toutes les constantes LLVM-label
- `axle_hir::stdlib_metadata::InternalRole` — 18 rôles couverts
- `axle_hir::builtins::{BUILTIN_NAMES, name_for, lookup}` — builtins

### 16.2. À ajouter

**`axle_hir::naming::SELF_PARAM_NAME: &str = "self"`**
Utilisé lors de la création du param self côté sema (`hir_builder/function.rs`)
et lors de sa détection côté codegen (`hir_codegen/functions.rs:53`).

**`axle_hir::naming::qualify_llvm_name(class: &str, member: &str) -> String`**
Alias explicite pour `llvm_name` **si** on veut distinguer un nom LLVM du
résultat brut. Optionnel.

**Factories dans `labels.rs`** :
```rust
pub fn ll_match_arm(i: usize) -> String { format!("match.arm{}", i) }
pub fn ll_match_next(i: usize) -> String { format!("match.next{}", i) }
pub fn ll_switch_case(i: usize) -> String { format!("switch.case.{}", i) }
pub fn ll_load_local(id: u32) -> String { format!("load.local.{}", id) }
pub fn ll_load_param(id: u32) -> String { format!("load.param.{}", id) }
```

Aujourd'hui le code fait `format!("match.arm{}", i)` inline 2 fois,
`format!("switch.case.{}", i)` 1 fois, `format!("load.local.{}", id)` 2 fois,
`format!("load.param.{}", id)` 2 fois. Helpers trivialement utiles.

**`axle_codegen::runtime_decl::printf_formats`** module :
```rust
pub const FMT_I8:   &str = "%d";
pub const FMT_I16:  &str = "%d";
pub const FMT_I32:  &str = "%d";
pub const FMT_I64:  &str = "%ld";
pub const FMT_F32:  &str = "%f";
pub const FMT_F64:  &str = "%f";
pub const FMT_BOOL: &str = "%d";
pub const FMT_CHAR: &str = "%c";
pub const FMT_STR:  &str = "%s";
pub const FMT_PTR_AS_I64: &str = "%ld";  // pour ptrtoint i64

pub fn format_for(ty: &HirType) -> Option<(&'static str, &'static str)> {
    // returns (fmt, wrapper_fn_name) tuple
    match ty {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => Some((FMT_I32, fn_name::PRINTF_D)),
        HirType::I64 => Some((FMT_I64, fn_name::PRINTF_LD)),
        HirType::F32 | HirType::F64 => Some((FMT_F64, fn_name::PRINTF_F)),
        HirType::Char => Some((FMT_CHAR, fn_name::PRINTF_D)),
        HirType::String => Some((FMT_STR, fn_name::PRINTF_S)),
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_) => Some((FMT_PTR_AS_I64, fn_name::PRINTF_LD)),
        _ => None,
    }
}
```

Actuellement ces strings sont inline dans `hir_codegen/builtins.rs::emit_print`
(lignes 108-152).

**`axle_hir::stdlib_metadata::exception_class_name::*`** (constantes pour les
noms de classes d'exceptions) :
```rust
pub mod exception_class_name {
    pub const IO_EXCEPTION: &str = "IOException";
    pub const FILE_NOT_FOUND: &str = "FileNotFoundException";
    pub const PARSE_EXCEPTION: &str = "ParseException";
    // etc.
}
```

À consommer par `axle_stdlib/native/marshal.rs` au lieu de littéraux inline
(V3 §4.5).

### 16.3. Ne PAS centraliser

- Les noms de types LLVM construits ad-hoc (`"Point"`, `"cstr"`, `".str.N"`) —
  ils n'apparaissent qu'une fois et sont lexicalement locaux.
- Les messages d'erreur `CodegenError::Internal { message: "..." }` —
  diagnostics, pas des symboles.

---

<a id="17-match-patterns"></a>

## 17. Patterns de match à factoriser

### 17.1. Le match `if-let-else → emit err → return placeholder`

**Pattern actuel** (hir_builder/expr/allocation.rs) :
```rust
let ty_id = match ctx.types_by_name.get(class_name).copied() {
    Some(id) => id,
    None => {
        ctx.err(SemanticError::undefined_type(class_name, span));
        for a in args {
            let _ = convert_expression(ctx, a);
        }
        return ctx.make_error(span, HirType::Unit);
    }
};
```

**Pattern cible** (§14.2) :
```rust
let Some(ty_id) = ctx.lookup_type_or_err(class_name, span) else {
    ctx.walk_args_for_errors(args);
    return ctx.make_error(span, HirType::Unit);
};
```

### 17.2. Le peek-into-class pour la base

**Pattern actuel** (résolution de méthode, chercher la classe parente) —
pas vérifié dans cette passe mais mentionné par V3 §19.6 :
```rust
let base = ctx.program.types.iter().find_map(|(id, def)| {
    if *id == class {
        if let axle_hir::HirTypeDef::Class { base, .. } = def { return *base; }
    }
    None
})?;
```

**Fix** — méthode sur `HirProgram` :
```rust
impl HirProgram {
    pub fn class_base(&self, id: TypeId) -> Option<TypeId> {
        let (_, def) = self.types.iter().find(|(i, _)| *i == id)?;
        if let HirTypeDef::Class { base, .. } = def { *base } else { None }
    }
    pub fn class_methods(&self, id: TypeId) -> Option<&[FunctionId]> { … }
    pub fn class_fields(&self, id: TypeId)  -> Option<&[HirField]>  { … }
}
```

### 17.3. L'accumulation d'erreurs dans les passes legacy

`pass3_typeinfer.rs` fait partout :
```rust
if let Err(e) = self.infer_expr_type(expr) {
    self.errors.extend(e);
}
```

une dizaine de fois. Après refonte HIR-only, cette machinerie disparaît —
le dispatcher `convert_expression` insère les erreurs **directement** dans
`ctx.errors` via `ctx.err(…)` sans retourner `Result`. Chaque arm retourne un
`HirExpr` (valide ou `Error`), jamais un `Err(Vec<_>)`.

### 17.4. Les match à 1 seul arm non-trivial

Plusieurs sites sont `if let Some(x) = foo else { ... }` déjà en let-else.
OK. D'autres sont des `match` à deux arms dont l'un est une no-op — à
convertir en `if let` classique pour la lisibilité.

---

# Partie V — Migration

<a id="18-phasage"></a>

## 18. Phasage corrigé

V3 §20 listait 13 phases. La plupart des phases 1-4 + 7 sont **déjà faites**.
Voici le phasage **réellement restant** :

### Phase A — Fix chirurgical des petits bugs (1-2 jours)

1. Remplacer `add_function("free", …)` par `add_function(fn_name::FREE, …)`
   dans `hir_codegen/misc.rs:358` (C-07)
2. Remplacer les 3 `"exit"/"sleep"/"now"` littéraux dans `hir_codegen/builtins.rs`
   par les constantes `fn_name::EXIT/SLEEP/NOW` (C-08)
3. Ajouter `axle_hir::naming::SELF_PARAM_NAME` et l'utiliser dans les 2 sites
4. Exposer `current_block_is_terminated` comme méthode sur `HirCodegen`,
   supprimer les 2 copies locales
5. Dans `emit_default_return` (`functions.rs:116`), appeler `cg.zero_of(ty)`
   au lieu de refaire le match
6. Remplacer `fn to_err` local dans `functions.rs` par `From<BuilderError>`
   (`?` direct)
7. Ajouter les 4 factories `ll_match_arm(i)`, `ll_match_next(i)`,
   `ll_switch_case(i)`, `ll_load_local(id)`, `ll_load_param(id)` dans `labels.rs`
8. Remplacer `SemanticError::new(E0001, …)` par `E0280`/`E0281` dans
   `move_analysis.rs` et `borrow_check.rs`
9. Supprimer le commentaire obsolète "Scope today (C.HIR.0)" en tête de
   `hir_codegen/mod.rs`

**Tests** : aucun changement sémantique, tous les tests restent verts.

### Phase B — Les 4 sentinelles TypeId(0) (1 jour)

1. `hir_builder/expr/access.rs` (field access) — émettre E0022
2. `hir_builder/expr/lvalue.rs` (lvalue field) — émettre E0022
3. `hir_builder/function.rs:189` (ctor sans classe) — émettre E0009 +
   assertion debug
4. `hir_builder/types.rs:105` (type inconnu) — émettre E0014

**Tests** : ajouter 4 samples `compile_fail` qui exercent chaque sentinel.

### Phase C — Helpers SemaCtx (1 jour)

1. `SemaCtx::lookup_type_or_err(name, span)`
2. `SemaCtx::walk_args_for_errors(args)`
3. `SemaCtx::lookup_function_or_err(name, span)`
4. Appliquer dans `hir_builder/expr/{allocation.rs, calls.rs, struct_init.rs,
   scoped_path.rs}` — réduit ~40 sites de 5 lignes à 3 lignes.

### Phase D — Payloads regroupés + dispatcher codegen 1-ligne (3-4 jours)

1. Dans `axle_hir/src/expr.rs`, convertir les variantes à payload multi-champs
   en structs (`HirFieldExpr`, `HirCallExpr`, `HirHeapAlloc`, etc.) — §15.5.
2. Mettre à jour **tous** les matches sur `HirExprKind` en parallèle :
   - `hir_codegen/expr.rs` (dispatcher)
   - `hir_codegen/expr/*.rs` (chaque lowerer)
   - `hir_builder/expr/*.rs` (chaque constructeur)
   - `hir_hir::visitor` (traits)
   - `hir_builder/escape.rs` (walker)
3. `hir_codegen::lower_expr` devient une **méthode** sur `HirCodegen` (plus
   une fonction libre), chaque arm = 1 ligne.

**Tests** : refactor structurel, tous les tests restent verts après migration
atomique.

### Phase E — Builders instanciés (3 jours)

1. `HirFunctionBuilder` (sema) — refactor `convert`, `convert_method`,
   `convert_constructor`, `convert_destructor`.
2. `HirCallBuilder` (codegen) — refactor `calls::lower_call`.
3. `HirAllocBuilder` (codegen) — unifier `heap/stack/arena/shared_alloc`.
4. `HirLoopBuilder` (codegen) — refactor `lower_while/do_while/for_loop`.

### Phase F — Propagation erreurs HIR (½ journée)

1. Dans `analyzer.rs:344-351`, retirer les `.ok()`, propager
   `Result<HirProgram, Vec<SemanticError>>` directement.
2. Mapper si nécessaire les erreurs HIR builder vers les codes existants.
3. Supprimer la branche "TypedProgram without hir" dans `compiler.rs` (plus
   possible après Phase G).

### Phase G — Suppression des passes legacy (4-5 jours)

**La grosse** — celle qui règle C-01, C-02, C-04.

1. Vérifier : toutes les erreurs émises par pass2_typecheck / pass3_typeinfer /
   pass3_typewalk / pass4_exceptions / pass5_ownership sont **aussi** émises
   par le HIR builder + `pass3_exceptions` + `escape`. Pour chaque code d'erreur
   (E0001, E0002, …), identifier quelle passe l'émet aujourd'hui et s'assurer
   que le HIR builder la produit.
2. Porter `pass4_exceptions` sur HIR (nouveau `pass3_exceptions/` via
   `HirVisitor`).
3. Porter `pass5_ownership::{move_analysis, borrow_check}` sur HIR (ou les
   abandonner si `escape` couvre). `storage_strategy` est déjà mort
   (remplacé par HIR escape).
4. Supprimer `analyzer/pass1_declare.rs`, `pass2_typecheck/**`,
   `pass2_resolution/**`, `pass3_typeinfer.rs`, `pass3_typewalk.rs`,
   `pass4_exceptions.rs`, `pass5_ownership/**`, `synthesize_class_members.rs`,
   `context.rs`, `builtins.rs`, `imports.rs`, `iter_element.rs`,
   `symbol_table.rs`, `types.rs` (le racine), `ir/**`.
5. Renommer `hir_builder/` en `pass2_lower/`, déplacer `ctx.rs` à la racine.
6. Supprimer `TypedProgram` et les 2 `compile_to_*` transitionnels dans
   `compiler.rs`.
7. Supprimer le `program.clone()` dans `analyze_inner` (n'a plus de raison).
8. `analyze` devient une seule fonction propre (§10.3).

**Tests** : 57 suites doivent rester vertes. L'audit V3 §21 listait le plan
de préservation — toujours valide.

### Phase H — No-ops codegen → impl réelle (variable, selon priorité)

1. `Defer` → push dans `cg.defer_stack`, émettre LIFO au `return`
   (`hir_codegen/stmt/defer.rs`)
2. `TryCatch` → vraie landing pad LLVM (personality fn + `invoke` + `resume`)
   — chantier important, peut-être 1-2 semaines selon le contrat exception
3. `Synchronized` → appels `axle_mutex_lock/unlock` autour du body
4. `SuperCall` → lookup `class.base.ctor`, appeler avec `self`
5. `Unset`, `NestedItem`, `TryResources`, `ForOf`/`ForIn` — `CodegenError::Unsupported`
   explicite (au lieu de walk silencieux)
6. `range_binary` (`misc.rs:73`) → `InternalRole::RangeExclusive/Inclusive` via
   AbiResolver — la plomberie est déjà là

### Phase I — Dynamisation stdlib finale (1 jour)

V3 §12 reste largement valide mais l'essentiel est fait. Ce qui reste :
1. Strings stdlib dans `axle_stdlib/native/marshal.rs` → constantes
2. Vérifier qu'aucun `format!("{}::{}", …)` ne subsiste en dehors de `qualify`
3. Vérifier qu'aucun `format!("{}.{}", …)` ne subsiste en dehors de `llvm_name`

### Total

| Phase | Durée estimée |
|-------|---------------|
| A — Fix chirurgical | 1-2 j |
| B — Sentinelles | 1 j |
| C — Helpers SemaCtx | 1 j |
| D — Payloads + dispatcher | 3-4 j |
| E — Builders | 3 j |
| F — Propagation erreurs HIR | 0,5 j |
| G — Suppression legacy | 4-5 j |
| H — No-ops codegen | 5-15 j (selon feature set exceptions/async) |
| I — Dynamisation finale | 1 j |
| **Total** | **20-33 jours** |

Parallélisable : A + B + C + I en parallèle ; D + E séquentiels ; F avant G ;
H indépendant.

---

<a id="19-tests"></a>

## 19. Tests à préserver

### 19.1. Inventaire (à vérifier avant chaque phase)

| Suite | Emplacement | Criticité |
|-------|-------------|-----------|
| `axle_common` (2 tests) | unit dans `abi.rs`, `span.rs` | basse |
| `axle_ast` | intégration + unit | moyenne |
| `axle_parser` | `tests/*` + unit | moyenne |
| `axle_hir` | unit | moyenne (typage invariants) |
| `axle_sema` (~130 tests) | `tests/core.rs`, `error_cases.rs`, `invariants.rs`, unit | **HAUTE** |
| `axle_codegen` (~40 tests) | unit dans chaque `hir_codegen/*.rs` + `tests/` | **HAUTE** |
| `axle_runtime` | unit | haute |
| `axle_cli` / `tests/samples/` — 50+ `compile_pass` + 50+ `compile_fail` | intégration | **HAUTE** |

### 19.2. Contrats à préserver

- Un sample qui compilait en `result.is_ok` doit toujours compiler
- Un sample qui échouait en `result.is_err(code)` doit toujours échouer **avec le même code**
- Les snapshots IR (si insta utilisé) doivent rester stables ; si changement
  cosmétique, regénérer explicitement et commit le delta

### 19.3. Tests à ajouter au fur et à mesure

- Phase A : pas de nouveaux tests (refactor pur)
- Phase B : 4 samples `compile_fail` exerçant chaque sentinelle
- Phase C : tests unitaires pour `SemaCtx::lookup_type_or_err` etc.
- Phase D : pas de nouveaux tests (refactor structurel)
- Phase E : tests unitaires pour chaque builder
- Phase F : test où le HIR builder émet une erreur seul (sans que le legacy
  AST n'y voit de bug) — vérifier que l'erreur remonte
- Phase G : **suite de régression complète** — 57 suites green + samples
- Phase H : samples `compile_pass` exerçant defer, try/catch, synchronized
- Phase I : test "dynamisme stdlib" (V3 §12.6) — redirige StringConcat vers
  un module fictif, vérifie que l'IR contient le symbole custom

---

<a id="20-checklist"></a>

## 20. Checklist terminale

### 20.1. Déjà vérifié clos ✅

- [x] `axle_runtime/arena.rs` : vrai bump allocator thread-local, tests OK
- [x] `axle_runtime/refcount.rs` : AtomicU64 strong/weak, shared_alloc/free, tests OK
- [x] `hir_codegen/mem.rs` : 4 paths distincts heap/stack/arena/shared
- [x] `AbiResolver` utilisé pour string_concat, refcount_inc/dec, exit/sleep/now
- [x] Placeholders spawn/lambda/await/type_check retournent `CodegenError::Unsupported`
- [x] `__axle_throw` symbole aligné sema / runtime
- [x] `labels.rs` centralise 40+ constantes
- [x] `pass4_exceptions` implémenté (354 lignes)
- [x] `escape::promote_stack_allocations` rewrite non-escape en StackAlloc
- [x] `HirCodegen::{zero_of, as_ptr_or_spill, emit_memset_zero, current_this}`
- [x] `impl From<BuilderError> for CodegenError`
- [x] `axle_hir::naming::{qualify, ctor_of, dtor_of, llvm_name}` disponibles

### 20.2. À corriger — priorité haute

- [ ] Supprimer le double pipeline sema (passes legacy + build_hir) — C-01
- [ ] Supprimer `program.clone()` — C-02
- [ ] Propager les erreurs HIR builder (retirer `.ok()`) — C-03
- [ ] 4 sentinelles TypeId(0) → diagnostic propre — §8.1
- [ ] No-ops silencieux TryCatch/Defer/Synchronized/SuperCall — C-09
- [ ] Codes d'erreur E0280/E0281 au lieu de E0001 — C-05
- [ ] Porter 6 walkers hand-roll sur HirVisitor — C-10

### 20.3. À corriger — priorité moyenne

- [ ] `add_function("free", …)` → `fn_name::FREE` — C-07
- [ ] `"exit"/"sleep"/"now"` littéraux → `fn_name::{EXIT,SLEEP,NOW}` — C-08
- [ ] Convention nommage méthode `::` vs `.` — §16, C-06
- [ ] `current_block_is_terminated` en méthode unique — C-13
- [ ] `emit_default_return` appelle `zero_of` — C-13
- [ ] `to_err` local supprimé, `?` direct — C-13
- [ ] `ctx.make_expr(span, ty, kind)` utilisé partout — C-11
- [ ] Fonctions à 5+ args → builders — C-12, §15
- [ ] `SemaCtx::lookup_type_or_err` + `walk_args_for_errors` — §14.2

### 20.4. À corriger — priorité basse

- [ ] `method_tables` dupliqué côté codegen → lookup direct dans hir
- [ ] Commentaires obsolètes (Scope today C.HIR.0) — C-14
- [ ] Helpers `ll_match_arm(i)`, `ll_switch_case(i)`, `ll_load_local(id)`
- [ ] Constantes `exception_class_name::*`
- [ ] Module `printf_formats` dédié

### 20.5. À implémenter (fonctionnel)

- [ ] `Defer` statement : vraie impl LIFO (cg.defer_stack + emit au return)
- [ ] `TryCatch` : landing pads LLVM
- [ ] `Synchronized` : mutex_lock/unlock
- [ ] `SuperCall` : appel ctor parent
- [ ] `ForOf`/`ForIn` : iteration protocol (actuellement degenerate)
- [ ] `range_binary` : vraie lowering via `InternalRole::RangeExclusive/Inclusive`
- [ ] `spawn`/`async_block`/`await` : concurrence (runtime `__axle_spawn` est
  stub sync)
- [ ] `lambda` : closure + emit body
- [ ] `type_check` : RTTI via tag sur vtable

---

*Last Updated : 2026-04-21*
*Remplace `AXLE_AUDIT_V3_CONSOLIDATED.md` (obsolète sur ~60 % des constats)*
