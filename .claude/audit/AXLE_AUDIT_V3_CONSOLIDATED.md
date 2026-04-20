# AUDIT V3 CONSOLIDÉ — COMPILATEUR AXLE

> **Version** : V3.1 (consolidée pour préparer le LSP)
> **Portée** : `axle_sema`, `axle_codegen`, `axle_hir`, `axle_runtime`, `axle_common::abi`, `axle_parser` (sections LSP-prep), et les contrats entre eux.
> **Commande** : rapport complet — diagnostic, refonte architecture, plan algorithmique, polish, dynamisation stdlib, réparation arena, **et préparation LSP** (error recovery, indexes, salsa-readiness, tolérance aux trous).
> **Préservé** : tous les tests unitaires, tous les samples `compile_pass` et `compile_fail`.
>
> **Contexte** : deux audits internes ont produit 5 900 lignes de diagnostic (`AXLE_SEMA_CODEGEN_REARCHITECTURE.md`, `AXLE_SUIT_AUDIT_REPORT.md`). Cette V3 consolidée ajoute **une 6ᵉ partie LSP-readiness** à la V3 initiale, couvrant les 9 chantiers qui préparent la codebase à l'intégration d'un Language Server Protocol sans nouveau refactor massif.
>
> **Pourquoi la consolidation** : la V3 initiale pose des fondations solides (HIR robuste, erreurs propagées, spans propres). Mais plusieurs besoins LSP-spécifiques n'étaient pas couverts : error recovery côté parser, tolérance aux nœuds HIR `Error` partout, indexes de lookup inverse (SpanIndex, SymbolIndex), API query-friendly pour salsa, gestion du code en cours d'édition. Les ajouter **après** l'application de V3 demanderait des retours arrière coûteux. Les prévoir **pendant** V3 est gratuit ou quasi.

---

## TABLE DES MATIÈRES

**Partie I — Diagnostic**

1. [Synthèse exécutive — 15 constats prioritaires](#1-synthèse-exécutive)
2. [Statut des audits précédents — delta depuis leur rédaction](#2-delta-audits)
3. [Le problème central : arena/refcount n'existent pas](#3-arena-fantome)
4. [Hardcoding stdlib — inventaire complet](#4-hardcoding-stdlib)
5. [Redondances et duplications — inventaire chirurgical](#5-redondances)
6. [Qualité du code — matches à 5 lignes, fonctions à trop d'arguments](#6-qualite-code)
7. [Bugs confirmés par lecture du code](#7-bugs-confirmes)

**Partie II — Architecture cible**

8. [Nouvelle topologie des crates](#8-topologie)
9. [Architecture sema post-refonte](#9-archi-sema)
10. [Architecture codegen post-refonte](#10-archi-codegen)
11. [Le runtime arena/refcount — implémentation réelle](#11-runtime-arena)
12. [Stdlib dynamique — contrat complet](#12-stdlib-dyn)

**Partie III — Plan algorithmique**

13. [Arbre d'appel complet sema](#13-arbre-sema)
14. [Arbre d'appel complet codegen](#14-arbre-codegen)
15. [Pipeline mémoire (Pass 6) — algorithme pas à pas](#15-pipeline-memoire)

**Partie IV — Polish du code**

16. [Helpers à extraire — catalogue complet avec avant/après](#16-helpers)
17. [Builders à instancier — remplacer les fonctions à 6+ arguments](#17-builders)
18. [Constantes et strings à centraliser](#18-constantes)
19. [Patterns de match à factoriser](#19-match-patterns)

**Partie V — Plan de migration**

20. [Phasage recommandé](#20-phasage)
21. [Préservation des tests — cartographie](#21-tests)
22. [Checklist finale](#22-checklist)

**Partie VI — LSP-readiness (CONSOLIDATION V3.1)**

23. [Synthèse : 9 chantiers LSP-prep](#23-lsp-synthese)
24. [Error recovery du parser](#24-error-recovery)
25. [Tolérance aux nœuds `Error` dans toutes les passes](#25-tolerance-error)
26. [SpanIndex — lookup `(file, offset) → HirNodeRef`](#26-span-index)
27. [SymbolIndex — lookup pour completion](#27-symbol-index)
28. [Reference index — find references / rename](#28-reference-index)
29. [API salsa-ready — queries canoniques](#29-salsa-ready)
30. [Gestion du code "unsaved"](#30-unsaved)
31. [Text sync via Rope — préparer les deltas](#31-text-sync)
32. [Cancellation-awareness](#32-cancellation)
33. [Checklist V3.1 consolidée](#33-checklist-v31)

---

# Partie I — Diagnostic

<a id="1-synthèse-exécutive"></a>

## 1. Synthèse exécutive — 15 constats prioritaires

| # | Constat | Fichier·s | Gravité | Cause racine | Fix en §… |
|---|---------|-----------|---------|--------------|-----------|
| **C-01** | **L'arena n'existe pas.** `axle_arena_allocate` = `libc::malloc`, `axle_arena_reset` = corps vide | `axle_runtime/src/ffi.rs:307-317` | 🔴 bloquant | Runtime jamais écrit | §3, §11 |
| **C-02** | **Refcount est un no-op.** `axle_refcount_increment/decrement` = stubs vides | `axle_runtime/src/ffi.rs:321-325` | 🔴 bloquant | Idem | §3, §11 |
| **C-03** | **Codegen confond les trois allocs.** `heap_alloc`/`stack_alloc`/`arena_alloc` → tous `alloc_and_construct` → `build_alloca` LLVM pur | `axle_codegen/src/hir_codegen/mem.rs:144-188` | 🔴 bloquant | Dispatch non implémenté | §10.4, §11 |
| **C-04** | **Pipeline sema+HIR duplicé.** `analyzer.rs` lance d'abord les 5 passes legacy (pass1→pass5) PUIS `build_hir()` — tout l'AST est walké deux fois | `axle_sema/src/analyzer.rs:314-334` | 🔴 bloquant | Migration inachevée | §9, §20 |
| **C-05** | **`program.clone()` imposé à chaque `analyze`.** L'entrée `&Program` est clonée ligne 312 | `axle_sema/src/analyzer.rs:312` | 🟠 haut | Mutation AST legacy | §9 |
| **C-06** | **4 sentinelles silencieuses restantes.** `TypeId::new(0)` sans diagnostic dans `types.rs:105`, `access.rs:70`, `lvalue.rs:55`, `function.rs:189` | multi | 🟠 haut | Fallbacks oubliés | §7.1 |
| **C-07** | **Strings stdlib hardcodées côté codegen.** `"std/io"` + `"__string_concat"` en dur alors que `StdlibMetadata::lookup_internal(InternalRole::StringConcat)` existe | `axle_codegen/src/hir_codegen/misc.rs:101`, `builtins.rs:217` | 🟠 haut | Intégration incomplète | §4, §12 |
| **C-08** | **`lookup_internal` jamais appelé depuis codegen.** Le crate `axle_hir` expose le mécanisme, codegen l'ignore et re-mangle | `axle_codegen/src/hir_codegen/misc.rs`, `builtins.rs` | 🟠 haut | API designed, pas cablée | §12 |
| **C-09** | **Incohérence de convention de nommage méthodes.** `mod.rs:133` insère `"Class::method"` comme clé, mais `function.rs:151` émet `"Class.method"` comme nom LLVM | `axle_sema/src/hir_builder/{mod,function}.rs` | 🟠 haut | 2 conventions co-existent | §4.3, §18 |
| **C-10** | **6 walkers AST hand-roll en parallèle.** `pass5_ownership::{move_analysis,storage_strategy,borrow_check}` + passes legacy sema réimplémentent chacun leur match exhaustif avec `_ => {}` catch-all | multi | 🟠 haut | Pas de visiteur unique | §6, §16 |
| **C-11** | **`storage_strategy` = `Storage::Heap` pour tout.** Commentaire MVP depuis 6 mois. Pas d'escape analysis | `axle_sema/src/analyzer/pass5_ownership/storage_strategy.rs:109` | 🟠 haut | Non implémenté | §15 |
| **C-12** | **`pass4_exceptions` est un stub.** `Ok(())` vide | `axle_sema/src/analyzer/pass4_exceptions.rs` | 🟡 moyen | Non implémenté | §9.6 |
| **C-13** | **Placeholders runtime silencieux.** `Spawn` → null, `Await` → zero, `RefcountInc/Dec` → passthrough, `Lambda` → null, `TypeCheck` → false, `Match` variants → default | `axle_codegen/src/hir_codegen/misc.rs` | 🟡 moyen | Non implémenté, pas d'erreur | §10.5 |
| **C-14** | **Verbosité match énorme.** Chaque arme des dispatchers expr/stmt répète `convert_expression/ctx.alloc_hir_node_id/HirExpr::new` — 25+ lignes identiques par thème | `axle_sema/src/hir_builder/expr/*.rs` | 🟡 moyen | Pas de builder | §16, §17 |
| **C-15** | **Fonctions à 5-6 arguments.** `function::convert_method(ctx, class_name, class_type_id, decl, span)`, `match_expr::check(ctx, value, arms, span)`, `allocation::new_expr(ctx, class_name, args, span)` — signature explose | multi | 🟡 moyen | Pas de builder | §17 |

### Thèse

Les 5 refontes orthogonales qui éliminent ces 15 constats :

1. **Runtime arena/refcount réels** (§11) — thread-local bump allocator + atomic refcount. Sans ça, tout le reste est théorique.
2. **HIR-only sema** (§9, §20) — suppression des passes legacy, conversion directe AST → HIR, `build_hir` devient le seul chemin. Règle le clone, le double walk, les sentinelles héritées.
3. **Visiteur unique + builders** (§16, §17) — `HirVisitor` trait + `HirExprBuilder` / `HirStmtBuilder`. Règle la répétition des 25 lignes par thème, les matches à 6 walkers parallèles, les signatures à 5 arguments.
4. **Stdlib 100 % dynamique** (§12) — `InternalRole` consommé partout (codegen inclus), strings de module éliminées, `StdlibMetadata` comme seule source de vérité.
5. **Pipeline mémoire Pass 6 complet** (§15) — CFG + escape analysis + storage selection + move check + refcount insertion + drop insertion.

---

<a id="2-delta-audits"></a>

## 2. Statut des audits précédents — delta depuis leur rédaction

Les deux audits internes (`AXLE_SEMA_CODEGEN_REARCHITECTURE.md` ~3 060 lignes, `AXLE_SUIT_AUDIT_REPORT.md` ~2 850 lignes) ont produit un diagnostic et un plan détaillés. Voici le statut **mesuré dans le code actuel** de chaque point clé.

### 2.1. Points fermés depuis les audits

| ID audit | Description | Statut réel | Preuve |
|----------|-------------|-------------|--------|
| B8 (string concat recalculé codegen) | Règle `Add` string recalculée en codegen | ✅ FERMÉ | Plus de branche AST → HIR émet `HirExprKind::StringConcat`, codegen dispatche dessus directement (`misc.rs:60`) |
| B12 (Inferred tolérés par Pass 6) | 12 variantes avec `resolved_type == None` acceptées | ✅ FERMÉ par design HIR | `HirType` n'a ni `Inferred` ni `Error`, `HirExpr.ty` est obligatoire |
| B13 / B18 (sentinelles `NodeId::synthetic` / `name.clone()`) | Collisions `NodeId::synthetic()` | ✅ partiellement fermé | `HirNodeId` monotone, mais **déplacé vers `TypeId::new(0)`** (cf. C-06) |
| B17 (codegen re-décide qu'une class est pointeur) | Pointer-casting ad-hoc en codegen | ✅ FERMÉ | `HirType::HeapOwned(User(id))` explicite, codegen lit la variante |
| B29 (dépendance `codegen → sema`) | Violation des layers | ✅ FERMÉ | Codegen ne dépend plus que de `axle_hir` + `axle_common` pour son travail ; dépendance vers `axle_sema` reste pour `TypedProgram` (à casser) |
| C.HIR.0 → 13b (bascule codegen) | Codegen AST → HIR | ✅ COMPLET | Codegen AST supprimé, plus de `emit/` ni `scope.rs` legacy |
| D-03 (builtins centralisés) | Double liste `BUILTIN_NAMES` | ✅ FERMÉ | `axle_hir::builtins` unique ; `classify()` codegen matche sur le **nom**, pas l'index |
| D-12 (stdlib refonte) | `prelude.toml` + `stdlib_meta.bin` | ✅ FERMÉ | Embedded via `include_bytes!`, `analyze_with_stdlib` toujours appelé |

### 2.2. Points partiellement fermés (régression ou déplacement)

| ID audit | Description | Statut | Remarque |
|----------|-------------|--------|----------|
| B2 (`program.clone()`) | Clone sur `analyze` | ⚠️ ENCORE LÀ | `analyzer.rs:312`. Bloqué tant que les passes legacy tournent |
| B3 (`collect_declarations` fail-fast) | `?` au premier doublon | ⚠️ ENCORE LÀ | `pass1_declare.rs` accumule mais s'arrête sur le premier Err de `self.symbol_table.define` |
| B4/B5/B6 (scope de Pass 2/3 mal géré) | `exit_scope` fermés, passe 3 re-définit | ⚠️ PASSES LEGACY TOUJOURS EN PROD | Elles tournent en parallèle du HIR builder (C-04). Mort à prévoir |
| B7 (dispatch `Add` → string_concat classifier) | Classification inversée en sema legacy | ⚠️ ENCORE LÀ côté legacy | Le HIR builder fait la bonne classification (`mod.rs:178`), mais `pass2_resolution/expr_string_concat.rs` tourne toujours |
| B9/B10/B11 (`move_analysis`, `borrow_check`, `storage_strategy`) | Analyses approximatives | ⚠️ ENCORE LÀ | `pass5_ownership/*.rs` non refactorés, toujours `_ => {}` partout |
| B14 (synth ctor/dtor portent `class_span`) | Diagnostics pointent sur la classe | ⚠️ DÉPLACÉ | `function.rs:224` : `convert_constructor(..., span)` où `span == decl.span == class_span`. Bug littéralement reproduit côté HIR |
| B15/B16 (Pass 4 exceptions stub) | `throw_ctx_stack` contourne l'absence | ⚠️ ENCORE LÀ | `analyzer.rs:65-67`, `pass4_exceptions.rs` stub |
| B26 (3 allocs = même impl) | `arena_allocate` = `stack_alloc` = `heap_alloc` | ❌ DÉPLACÉ côté HIR codegen | `hir_codegen/mem.rs:144-188` — 3 fonctions, 1 impl |

### 2.3. Nouveaux constats que l'audit V2 (SUIT) annonçait corrigés mais qui ne le sont pas

| ID roadmap | Affirmation | Réalité | Preuve |
|-----------|-------------|---------|--------|
| `hir-migration.md:78-99` | « tous les sentinelles portent un diagnostic (D-02 ✅) » | **FAUX** — 4 sites restants | grep : `access.rs:70`, `lvalue.rs:55`, `function.rs:189`, `types.rs:105` |
| `remaining.md:11-43` | « HIR builder error propagation — Priority 1 » | ⚠️ **TOUJOURS OUVERT** | `analyzer.rs:331-334` utilise encore `.ok()`, les erreurs builder sont droppées |
| `remaining.md:70-75` | « R-06 dead HIR variants » — ArenaAllocate/RefcountInc/Dec | ⚠️ **Statut confus** : ArenaAllocate **est** émis par `hir_builder/expr/allocation.rs::arena_allocate`, mais l'AST ne produit pas cette variante (elle vient d'une passe jamais écrite). RefcountInc/Dec sont émis par `pointer_ops::refcount_inc/dec` en réponse à l'AST `RefcountIncrement`/`RefcountDecrement` — l'AST les a, mais aucun code user ne les écrit. Donc variantes mortes en prod |
| Roadmap revendique 57 suites green | Vrai, mais placeholders runtime silencieux | ⚠️ Les tests valident que LLVM IR *verify*, pas qu'il *s'exécute correctement*. Spawn qui return null, Lambda qui return null, arena = malloc → le binaire link mais le programme est incorrect. |

### 2.4. Résumé

Les audits V1/V2 sont **excellents comme diagnostic** mais :
- le travail de **migration** a avancé côté bascule codegen (✅) et HIR builder (✅),
- le travail de **conclusion** (supprimer le legacy, implémenter le runtime, cabler la stdlib dynamique, terminer Pass 5/6 mémoire) est **entièrement ouvert**.

Le présent audit V3 fournit les plans concrets pour cette phase de conclusion.

---

<a id="3-arena-fantome"></a>

## 3. Le problème central — l'arena allocation n'existe pas

C'est **la** valeur proposition d'Axle (cf. `AXLE_COMPLETE_LANGUAGE_SPECIFICATION.md` : « 7× faster HTTP servers »). Elle repose sur une chaîne de quatre composants. **Les quatre sont des stubs**.

### 3.1. Composant 1 — Runtime : `axle_runtime::ffi`

```rust
// crates/axle_runtime/src/ffi.rs:307-317 — code réel actuel
#[no_mangle]
pub extern "C" fn axle_arena_allocate(size: usize) -> *mut u8 {
    if size == 0 { return std::ptr::null_mut(); }
    unsafe { libc::malloc(size) as *mut u8 }   // ← juste malloc !
}

#[no_mangle]
pub extern "C" fn axle_arena_reset() {}         // ← corps vide !
```

Un commentaire dit « Simple bump allocator stub: delegates to malloc for MVP ». Conséquence : il n'y a **pas d'arena**. Chaque `arena_allocate` est un syscall malloc, et `arena_reset` ne libère rien (pire : les allocations précédentes **fuient**).

```rust
// ffi.rs:321-325 — refcount
pub extern "C" fn axle_refcount_increment(_ptr: *mut u8) {}
pub extern "C" fn axle_refcount_decrement(_ptr: *mut u8) {}
```

Aucun comptage. Si on émettait des appels `refcount_decrement` (ce que le codegen ne fait pas non plus), ils ne feraient rien.

### 3.2. Composant 2 — Codegen : `hir_codegen/mem.rs`

```rust
// mem.rs:144-188 — code réel
pub(super) fn heap_alloc<'ctx>(cg, ty, args) -> Result<...> {
    alloc_and_construct(cg, ty, args, "heap.alloc")
}
pub(super) fn stack_alloc<'ctx>(cg, ty, args) -> Result<...> {
    alloc_and_construct(cg, ty, args, "stack.alloc")
}
pub(super) fn arena_alloc<'ctx>(cg, ty, args) -> Result<...> {
    alloc_and_construct(cg, ty, args, "arena.alloc")
}

fn alloc_and_construct(cg, ty, args, name) -> Result<...> {
    let ptr = alloc_zero_init(cg, ty, name)?;  // ← build_alloca LLVM pur
    // ...appel constructeur...
}
```

**Les trois fonctions font la même chose.** Seul diffère le string label (debug-only). Aucun appel à `arena_allocate` runtime, aucun appel à `malloc`. Tout est `alloca` LLVM, **y compris pour les objets long-lived qui devraient vivre au-delà de la fonction**. Un `new User()` retourné depuis une fonction pointe donc vers la stack désallouée.

Le fichier `axle_common/abi.rs:394-416` définit pourtant :
```rust
RuntimeFnDef { axle_name: fn_name::ARENA_ALLOCATE, llvm_symbol: symbol::ARENA_ALLOCATE, ... }
RuntimeFnDef { axle_name: fn_name::ARENA_RESET,    llvm_symbol: symbol::ARENA_RESET, ... }
RuntimeFnDef { axle_name: fn_name::REFCOUNT_INCREMENT, ... }
RuntimeFnDef { axle_name: fn_name::REFCOUNT_DECREMENT, ... }
```

**Les symboles runtime sont déclarés, mais personne ne les appelle côté codegen.**

### 3.3. Composant 3 — Sema : `hir_builder/expr/allocation.rs`

```rust
// allocation.rs:76-82 — code réel
HirExpr::new(
    ctx.alloc_hir_node_id(), span,
    HirType::ArenaRef(Box::new(HirType::User(ty_id)), ArenaId::new(0)),
    HirExprKind::ArenaAlloc {
        ty: ty_id,
        args: hir_args,
        arena: ArenaId::new(0),  // ← hardcoded
    },
)
```

`ArenaAlloc` est émis seulement quand l'AST contient la variante `ExpressionKind::ArenaAllocate`. **Aucun code user n'écrit cette variante**. Aucune passe sema ne la produit non plus (la passe d'escape analysis censée le faire n'est **pas écrite**).

Résultat : la branche `ArenaAlloc` du codegen n'est jamais atteinte, **et** sema n'a aucun mécanisme pour décider qu'un `new X()` doit devenir un `ArenaAlloc`.

### 3.4. Composant 4 — Pass 5 ownership : `storage_strategy.rs`

```rust
// storage_strategy.rs:108-115 — code réel
ExpressionKind::New { args, .. } => {
    // MVP policy: every `new` allocates on the heap.
    // Future escape analysis will switch scope-local allocations
    // to Arena or Stack.
    map.set_storage(expr.id, Storage::Heap);
    for a in args { visit_expr(a, map); }
}
```

La passe **assigne systématiquement `Storage::Heap`**, écrit le résultat dans `OwnershipMap`, et **personne ne le lit**. Le HIR builder ne consulte jamais `ownership_map` pour choisir entre `HeapAlloc`/`ArenaAlloc`/`StackAlloc` — il émet toujours `HeapAlloc` pour un AST `New` (`allocation.rs:47`).

### 3.5. Bilan de la chaîne

```
┌─────────────────────────────────────────────────────────────┐
│ User écrit: let u = new User()                              │
└──────────────────────┬──────────────────────────────────────┘
                       ▼
┌─────────────────────────────────────────────────────────────┐
│ Parser: ExpressionKind::New                    ✅ ok        │
└──────────────────────┬──────────────────────────────────────┘
                       ▼
┌─────────────────────────────────────────────────────────────┐
│ Sema Pass 5 storage_strategy:                               │
│   map[expr.id] = Storage::Heap                 ❌ ignoré    │
└──────────────────────┬──────────────────────────────────────┘
                       ▼
┌─────────────────────────────────────────────────────────────┐
│ Sema HIR builder:                                           │
│   émet HeapAlloc { ty } toujours             ❌ pas le choix│
│   ArenaAlloc n'est jamais émis                              │
└──────────────────────┬──────────────────────────────────────┘
                       ▼
┌─────────────────────────────────────────────────────────────┐
│ Codegen mem.rs:                                             │
│   HeapAlloc → alloc_zero_init → build_alloca ❌ STACK !     │
│   (devrait appeler `malloc` via runtime)                    │
└──────────────────────┬──────────────────────────────────────┘
                       ▼
┌─────────────────────────────────────────────────────────────┐
│ Runtime:                                                    │
│   axle_arena_allocate = libc::malloc         ❌ pas d'arena │
│   axle_arena_reset = {}                      ❌ fuite mémo. │
│   axle_refcount_inc/dec = no-op              ❌ pas de RC   │
└─────────────────────────────────────────────────────────────┘
```

**Conclusion** : le langage Axle compile et produit du code qui tourne, mais **toutes les promesses sur l'allocation sont théoriques**. Un HTTP server écrit en Axle aujourd'hui alloue tout sur la stack (et plante quand on retourne un objet) ou fuit (quand on appelle `arena_allocate` qui délègue à malloc sans reset).

### 3.6. Sévérité

Tous les samples actuels passent parce qu'ils ne testent pas la persistance mémoire :
- `ownership/new.axle` : crée un objet, ne le retourne pas → alloca suffit
- `07_advanced/memory.axle` : `malloc`/`free` explicite via FFI C → ne passe pas par arena

**Dès qu'un test stocke un objet dans un champ d'une classe stockée dans une variable de fonction appelante, il plantera.** Le compilateur ne peut pas aller en prod dans cet état.

Le fix complet est décrit en §11.

---

<a id="4-hardcoding-stdlib"></a>

## 4. Hardcoding stdlib — inventaire complet

Tu l'avais signalé : « j'aime pas quand on hardcode des termes stdlib ». Voici tous les sites où une chaîne `"std/..."`, `"__axle_..."`, ou un nom de fonction stdlib apparaît en dur.

### 4.1. Dans le codegen — les fautes les plus graves

**Fichier `axle_codegen/src/hir_codegen/misc.rs:101`** — string concat :
```rust
let ffi_name = stdlib_symbol::mangle(mod_path::IO, fn_name::STRING_CONCAT_INTERNAL);
```
Module (`std/io`) et symbole (`__string_concat`) sont choisis en dur. Or `axle_hir::stdlib_metadata::InternalRole::StringConcat` existe précisément pour ça, et `SemaCtx::lookup_internal(InternalRole::StringConcat)` retourne le `HirFunctionExport` avec `ffi_symbol` déjà mangé. **Le codegen ne l'utilise jamais.**

**Fichier `axle_codegen/src/hir_codegen/builtins.rs:217`** — exit/sleep/now :
```rust
let mangled = stdlib_symbol::mangle(mod_path::SYSTEM, short_name);
```
M�me problème. `short_name` vient de `"exit"`/`"sleep"`/`"now"` locaux, et on concatène avec `"std/system"` en dur.

**Fichier `axle_codegen/src/hir_codegen/misc.rs:371`** — throw :
```rust
cg.module.add_function(fn_name::AXLE_THROW, fn_type, None)
```
Accroche directement `axle_throw` (runtime FFI). Devrait passer par `InternalRole::Throw` (à ajouter).

### 4.2. Les labels LLVM d'alloc

**Fichier `axle_codegen/src/hir_codegen/mem.rs:149-165`** :
```rust
alloc_and_construct(cg, ty, args, "heap.alloc")
alloc_and_construct(cg, ty, args, "stack.alloc")
alloc_and_construct(cg, ty, args, "arena.alloc")
```
Ces 3 littéraux sont des **noms de valeurs LLVM** (apparaissent dans le `.ll`). Pas un gros risque, mais incohérent avec le reste qui passe par `axle_common::abi`. À centraliser dans `axle_codegen/src/labels.rs`.

Autres labels partout : `"ctor"`, `"match.merge"`, `"match.slot"`, `"match.eq"`, `"match.val"`, `"match.arm{}"`, `"match.next{}"`, `"print.sext"`, `"print.fpext"`, `"str.concat"`, `"if.then"`, `"if.else"`, `"if.merge"`, `"ifx.then"`, `"ifx.else"`, `"ifx.merge"`, `"while.header"`, `"while.body"`, `"while.exit"`, `"do.body"`, `"do.cond"`, `"do.exit"`, `"for.header"`, `"for.body"`, `"for.update"`, `"for.exit"`, `"loop.body"`, `"loop.exit"`, `"free.call"`, `"throw.call"`. Minimum 30 littéraux, dispersés. À regrouper (cf. §18).

### 4.3. Convention de nommage des méthodes — **BUG latent**

**Fichier `axle_sema/src/hir_builder/mod.rs:133`** (clé de `functions_by_name`) :
```rust
let key = format!("{}::{}", c.name, meth.name);   // "Counter::inc"
ctx.functions_by_name.insert(key, FunctionId::new(next_fn));
```

**Fichier `axle_sema/src/hir_builder/function.rs:151`** (nom LLVM) :
```rust
name: format!("{}.{}", class_name, decl.name),   // "Counter.inc"
```

La **clé de recherche** utilise `::`, le **nom LLVM final** utilise `.`. Les deux ne sont jamais comparés directement aujourd'hui, donc ça ne casse pas — mais :
1. Si demain le stdlib loader ou un outil externe essaie de résoudre une méthode par son nom LLVM, il ne trouvera pas.
2. Le code de `type_def.rs:90` (`let key = format!("{}::{}", decl.name, m.name)`) et `mod.rs:168, 266` (ImplBlock) répètent le `::` en dur partout.
3. `axle_hir::naming::qualify(class, member)` existe précisément pour ça et produit `"Class::member"` — **il n'est jamais utilisé dans le HIR builder**.

**Fix** : tout passe par `axle_hir::naming::qualify()` pour les clés ET par `axle_hir::naming::llvm_name()` (à créer) pour les noms LLVM. Une seule source, deux fonctions qui expriment les deux conventions.

### 4.4. Dans le build script stdlib

**Fichier `axle_stdlib/build.rs`** :
```rust
// build.rs:472
module_path: format!("std/{}", stem),    // hardcode le préfixe "std/"
// build.rs:581
module_path.trim_start_matches("std/"),
```

Le préfixe `"std/"` est en dur à deux endroits. Correct dans la pratique mais fragile — une constante `MODULE_PREFIX: &str = "std/"` dans `axle_common::abi::stdlib_symbol` serait utilisée partout.

### 4.5. Dans `axle_stdlib/native/marshal.rs`

```rust
"std/io::IOException"
"std/io::FileNotFoundException"
```
Noms de classes exceptions stdlib hardcodés côté runtime Rust. Ces strings devraient être **des constantes** exposées par `axle_hir::stdlib_metadata` (et cohérentes avec ce que le build.rs émet).

### 4.6. Résumé — la stdlib doit devenir 100 % dynamique

Le contrat `axle_hir::stdlib_metadata` est bien conçu :

```rust
pub enum InternalRole {
    SpawnTask, AwaitFuture, MakeAsyncFuture,
    StringConcat, StringifyAndConcat,
    ArrayIndexGet, ArrayIndexSet,
    RangeExclusive, RangeInclusive,
}

impl StdlibMetadata {
    pub fn lookup_function(&self, module, name) -> Option<&HirFunctionExport>;
    // InternalRole → QualifiedName → HirFunctionExport → ffi_symbol
}
```

**Tout ce qu'il manque** :
1. Passer le `StdlibMetadata` au codegen (aujourd'hui codegen ne voit que le `HirProgram`).
2. Remplacer les hardcodes par `meta.lookup_internal(role).ffi_symbol`.
3. Ajouter les rôles manquants : `Free`, `Throw`, `ArenaAllocate`, `ArenaReset`, `RefcountInc`, `RefcountDec`.

Le plan complet est en §12.

---

<a id="5-redondances"></a>

## 5. Redondances et duplications — inventaire chirurgical

### 5.1. `llvm_err` dupliqué dans chaque fichier codegen

```rust
// Répété dans : mem.rs, misc.rs, calls.rs, ops.rs, logic.rs, assignment.rs,
// aggregates.rs, control.rs, builtins.rs, casts.rs — 10 fichiers au moins
fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError { message: e.to_string() }
}
```

**Fix** : `impl From<inkwell::builder::BuilderError> for CodegenError` dans `error.rs`. Permet ensuite `?` direct. Gain : 10 copies supprimées.

### 5.2. `zero_of(ty: BasicTypeEnum) -> BasicValueEnum` dupliqué

Apparaît quasi identique dans `misc.rs:298`, `functions.rs:110-133` (inliné), `aggregates.rs` (via des patterns `const_zero`). Le match sur `IntType / FloatType / PointerType / ArrayType / StructType / VectorType` est réécrit 3-4 fois.

**Fix** : méthode `impl HirCodegen { fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> }`.

### 5.3. Le pattern `spill struct value to alloca for GEP`

**Mem.rs:39-50**, **assignment.rs:69-82**, **mem.rs:68-84**, **aggregates.rs:24-40**. Même bloc :
```rust
let recv_ptr = match recv_val {
    BasicValueEnum::PointerValue(p) => p,
    other => {
        let ty = other.get_type();
        let tmp = cg.builder.build_alloca(ty, "recv.tmp").map_err(llvm_err)?;
        cg.builder.build_store(tmp, other).map_err(llvm_err)?;
        tmp
    }
};
```

**Fix** : helper `impl HirCodegen { fn as_ptr_or_spill(&mut self, v: BasicValueEnum<'ctx>, label: &str) -> Result<PointerValue<'ctx>, CodegenError> }`.

### 5.4. Les 6 walkers parallèles dans sema

Déjà documenté dans les audits précédents :

| Walker | Fichier | Cas ignorés (catch-all `_ => {}`) |
|--------|---------|-----------------------------------|
| `move_analysis::count_in_stmt` | `pass5_ownership/move_analysis.rs` | TryCatch, TryResources, Synchronized, Unset, Break, Continue, Free, Throw en partie |
| `move_analysis::count_in_expr` | idem | Lambda, Spawn, AsyncBlock, Await, Block, Error, StringInterpolation, Dereference, AddressOf, Malloc, RefcountInc/Dec, StructInit, TupleInit, ScopedPath, SafeFieldAccess, CompoundAssignment, Pre/Post*Inc/Dec |
| `storage_strategy::visit_stmt` | `storage_strategy.rs` | idem + TryCatch, Synchronized, Unset, Break, Continue, Throw, Free |
| `storage_strategy::visit_expr` | idem | idem |
| `borrow_check::scan_stmt` | `borrow_check.rs` | idem |
| Legacy `pass2_typecheck::check_statement` | | couvert |
| Legacy `pass3_typewalk` | `pass3_typewalk.rs` | inconnu exactement |

**6 × ~200 lignes de match = 1 200 lignes dupliquées**. Ajouter une variante à l'AST demande de toucher chacun, sinon comportement silencieusement faux.

**Fix** : trait `HirVisitor` déjà présent dans `axle_hir::visitor` (790 lignes) — **mais aucune des passes legacy ne l'utilise**. Les porter une par une sur `HirVisitor` (après avoir migré leur consommation AST → HIR).

### 5.5. Les variantes de `new HirExpr::new(...)` dans chaque thème

Chaque fichier `hir_builder/expr/*.rs` répète ce pattern :
```rust
HirExpr::new(
    ctx.alloc_hir_node_id(),
    span,
    ty,
    HirExprKind::<Variant> { ... },
)
```
25 fichiers, ~50 sites au total. Un `impl SemaCtx { fn mk_expr(&mut self, span, ty, kind) -> HirExpr }` supprime le bruit (cf. §16.1).

### 5.6. Conversions AST → HIR de paramètres — 3 copies

- `function::convert` ligne 58 : `decl.params.iter().map(|p| lower_param(ctx, p)).collect()`
- `function::convert_method` ligne 127 : `decl.params.iter().map(|p| lower_param(ctx, p))` (après `self`)
- `function::convert_constructor` ligne 207 : idem

C'est propre parce que `lower_param` est factorisé. Mais les **3 wrappers** répètent : `ctx.scope.reset(); ctx.current_locals.clear(); ctx.reset_function_ids();` puis `resolve_type(ctx, &decl.return_type, span)` puis `throws.iter().map(...).collect()` puis `body = block::convert(ctx, &decl.body)` puis `locals = std::mem::take(&mut ctx.current_locals)` puis un `HirFunction { id: FunctionId::new(0), ... }`.

**Fix** : `HirFunctionBuilder` instancié (cf. §17.1).

### 5.7. Le pattern de visite arg-list `for a in args { convert_expression(ctx, a); }` répété en cas d'erreur

Dans `allocation.rs` (3 fois), `calls.rs` (2 fois), un pattern type :
```rust
let Some(id) = ctx.types_by_name.get(class_name) else {
    ctx.err(...);
    for a in args {
        let _ = convert_expression(ctx, a);   // pour que les erreurs s'accumulent
    }
    return HirExpr::error(...);
};
```

**Fix** : helper `fn walk_args_for_errors(ctx: &mut SemaCtx, args: &[AstExpression])`.

### 5.8. Les patterns « IR verify » dans les tests

Chaque test codegen termine par :
```rust
let ctx = Context::create();
let mut hir = HirProgram::new();
hir.push_function(...);
let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
m.verify().unwrap();
```

Répété dans 30+ tests. Un helper de test `fn compile_and_verify(hir: HirProgram) -> Module<'ctx>` simplifierait tout.

---

<a id="6-qualite-code"></a>

## 6. Qualité du code — matches à 5 lignes, fonctions à trop d'arguments

### 6.1. Matches verbeux dans les dispatchers

Le dispatcher `hir_codegen/expr.rs` match sur **40 variantes** de `HirExprKind`, chaque arme produit 2-8 lignes. Total : 100+ lignes. Ça ne peut pas descendre en dessous de ~45 lignes (une par variante) mais **le bruit est énorme**. Extrait :

```rust
HirExprKind::Field { receiver, index, origin } => {
    super::mem::field(cg, receiver, *index, *origin, &expr.ty)
}
HirExprKind::Index { receiver, idx } => {
    super::mem::index(cg, receiver, idx, &expr.ty)
}
HirExprKind::StructInit { ty, fields } => {
    super::mem::struct_init(cg, *ty, fields)
}
HirExprKind::HeapAlloc { ty, args } => super::mem::heap_alloc(cg, *ty, args),
```

Chaque ligne passe `cg` + destruction du pattern + appel. **Le cg pourrait être capturé** par une méthode sur un objet visiteur :

```rust
// AVANT :
fn lower(cg: &mut HirCodegen, expr: &HirExpr) -> ... {
    match &expr.kind {
        HirExprKind::Field { receiver, index, origin } => super::mem::field(cg, receiver, *index, *origin, &expr.ty),
        HirExprKind::Index { receiver, idx } => super::mem::index(cg, receiver, idx, &expr.ty),
        // ...
    }
}

// APRÈS :
impl<'ctx> HirCodegen<'ctx> {
    fn lower_expr(&mut self, expr: &HirExpr) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &expr.kind {
            HirExprKind::Field(f) => self.lower_field(expr, f),
            HirExprKind::Index(i) => self.lower_index(expr, i),
            HirExprKind::StructInit(s) => self.lower_struct_init(s),
            // ...
        }
    }
}
```

Ça demande de regrouper les payloads des variantes dans des structs (`HirFieldExpr`, `HirIndexExpr`, …). Gain : chaque arme devient 1 ligne, et les paramètres se passent par `self`.

### 6.2. Fonctions à 5+ arguments

Les audits précédents recommandaient <4 arguments. Voici les délinquantes :

| Fonction | Arguments | Fichier |
|----------|-----------|---------|
| `convert_constructor(ctx, class_name, decl, span)` | 4 | `hir_builder/function.rs:175` |
| `convert_method(ctx, class_name, class_type_id, decl, span)` | **5** | `hir_builder/function.rs:98` |
| `convert_destructor(ctx, class_name, body, span)` | 4 | `hir_builder/function.rs:230` |
| `match_expr::match_expr(cg, scrutinee, arms, result_ty)` | 4 | `hir_codegen/misc.rs:199` |
| `stmt::lower_if(cg, condition, then_block, else_block, else_if)` | **5** | `hir_codegen/stmt.rs:~260` |
| `stmt::lower_for_loop(cg, init, condition, update, body)` | **5** | `hir_codegen/stmt.rs:133` |
| `dispatch_binary(ctx, left, op, right, span)` | 5 | `hir_builder/expr/mod.rs:165` |
| `function_call(ctx, callee, args, span)` | 4 | `hir_builder/expr/calls.rs:19` |
| `method_call(ctx, object, method, args, span)` | **5** | `hir_builder/expr/calls.rs:92` |
| `new_expr(ctx, class_name, args, span)` | 4 | `hir_builder/expr/allocation.rs:26` |
| `arena_allocate(ctx, class_name, args, span)` | 4 | idem |
| `struct_init(ctx, name, fields, span)` | 4 | idem |
| `compile_hir_to_module(hir, context, module_name)` | 3 | `hir_codegen/mod.rs:57` |
| `lower_variable_decl(cg, local, name, ty, init)` | **5** | `hir_codegen/stmt.rs` |

**Règle proposée** : ≥4 arguments → builder ou struct. Voir §17.

### 6.3. Manque d'assertions de forme

Le HIR est censé être « toujours typé, tous les ids résolus ». Mais aucune assertion **systémique** ne le vérifie. Il y a bien `HirProgram::assert_well_formed` (`program.rs:212-240`) mais elle ne vérifie que la densité des ids — **pas** que les ids référencés existent.

Exemple : `Call { target: Function(FunctionId(999)) }` passerait silencieusement. Codegen accéderait à `cg.functions.get(999)` → `None` → Internal error opaque.

**Fix** : une fonction `HirProgram::validate_references(&self) -> Result<(), Vec<...>>` qui walk le HIR et vérifie :
- tout `FunctionId` référencé < `functions.len()`
- tout `TypeId` référencé < `types.len()`
- tout `LocalId` référencé appartient à `functions[i].locals`
- tout `ParamId` référencé appartient à `functions[i].params`
- `StringLiteral(id)` → `id < strings.len()`

À appeler en fin de `build_hir` en debug, et en début de `compile_hir_to_module` en debug.

### 6.4. Documentation déclarative mais mensongère

Plusieurs commentaires décrivent un comportement qui n'est pas celui du code :
- `hir_codegen/mem.rs:139` : « Storage-class refinement (`HeapOwned` vs `HeapShared` vs `StackOwned` vs `ArenaRef`) lives on the HIR type itself » — **faux** : le codegen utilise toutes ces variantes comme un simple pointer opaque, aucune différence.
- `storage_strategy.rs:14-17` : « Future escape analysis will switch scope-local allocations to Arena or Stack » — jamais implémenté, commentaire depuis > 6 mois.
- `analyzer.rs:52-53` : « Performs four passes of semantic analysis » — il y en a 5, plus une 6e (HIR builder) qui refait tout le travail.
- `analyzer/pass5_ownership/mod.rs:7-9` : « full pipeline described in §8.5 of the audit » — aucun §8.5 n'existe, et le pipeline n'est pas en place.

Un doc-comment qui ment est pire qu'une absence. **Règle** : CI qui échoue si un commentaire dit « X will be done » et que X n'est pas tracé dans la roadmap.

---


<a id="7-bugs-confirmes"></a>

## 7. Bugs confirmés par lecture du code

### 7.1. Sentinelles sans diagnostic (4 sites)

Malgré la roadmap `hir-migration.md:78-99` qui affirme « D-02 ✅ — Every `TypeId::new(0)` / `FunctionId::new(0)` remaining in hir_builder is accompanied by a ctx.err(...) call or guarded by .expect() », **4 sites contredisent** :

**Site 1** — `crates/axle_sema/src/hir_builder/expr/access.rs:70` :
```rust
HirExprKind::Field {
    receiver: Box::new(receiver),
    index,
    origin: origin.unwrap_or(TypeId::new(0)),    // ← aucun ctx.err() si None
},
```
Le `Some(origin)` vient bien de `receiver_type_id()`; le `None` passe à `TypeId(0)` sans diagnostic. Si une expression `foo.bar` apparaît sur un receiver de type non-user (tuple, lambda, primitive), le HIR porte un `Field { origin: TypeId(0) }` et codegen va regarder `user_types[0]`.

**Site 2** — `crates/axle_sema/src/hir_builder/expr/lvalue.rs:55` : même pattern.

**Site 3** — `crates/axle_sema/src/hir_builder/function.rs:189` :
```rust
let class_type_id = ctx
    .types_by_name
    .get(class_name)
    .copied()
    .unwrap_or(TypeId::new(0));   // ← sans diagnostic
```
Un constructeur dont le nom de classe est absent de la table → `TypeId(0)`. Ne peut pas arriver en pratique (pre-pass insère d'abord la classe, puis le ctor), mais la garantie est **dynamique**, pas structurelle.

**Site 4** — `crates/axle_sema/src/hir_builder/types.rs:105` :
```rust
AxleType::Named { name, .. } => match ctx.types_by_name.get(name).copied() {
    Some(id) if ctx.class_type_ids.contains(&id) => HirType::HeapOwned(Box::new(HirType::User(id))),
    Some(id) => HirType::User(id),
    None => HirType::User(TypeId::new(0)),    // ← silencieux
},
```
Commentaire : « An unknown name still builds a `User(TypeId(0))` — the caller's legacy passes will already have reported the underlying "unknown type" issue ». Ce commentaire a un problème : **quand les passes legacy seront retirées (objectif prioritaire), ce fallback devient un bug silencieux**.

**Fix unique** : ajouter `ctx.err(SemanticError::undefined_type(...))` à chacun des 4 sites, retourner `HirType::Unit` ou `HirExpr::error` selon le contexte.

### 7.2. `AXLE_THROW` déclaré deux fois

**`axle_common/abi.rs`** liste :
- `fn_name::THROW = "throw"` (user-level)
- `fn_name::AXLE_THROW = "axle_throw"` (C-level FFI émis par codegen)
- `symbol::THROW = "__axle_throw"` (LLVM symbol)

Le commentaire dit : « Distinct from the user-level `THROW = "throw"` and from the Rust internal `__axle_throw` in axle_runtime. »

Mais `hir_codegen/misc.rs:371` fait :
```rust
cg.module.add_function(fn_name::AXLE_THROW, fn_type, None)
```
Ce qui ajoute une fonction LLVM nommée `"axle_throw"`. **Mais le runtime (`axle_runtime/src/ffi.rs:349`) exporte `__axle_throw` (avec double underscore)**. Le linker cherchera donc `axle_throw`, ne le trouvera pas, et le `throw` émis produit un symbole non résolu.

**Preuve** : `grep '#\[no_mangle\]\|pub extern' axle_runtime/src/ffi.rs | grep throw` →
```
pub extern "C" fn __axle_throw(exception: *mut u8) -> !
```

**Fix** : `fn_name::AXLE_THROW` et `symbol::THROW` doivent être le même symbole (`"__axle_throw"`), et le codegen doit utiliser `symbol::THROW`.

### 7.3. `free` n'utilise pas la constante ABI

**`hir_codegen/misc.rs:333-341`** :
```rust
let free_fn = match cg.module.get_function(fn_name::FREE) {
    Some(f) => f,
    None => {
        let fn_type = cg.context.void_type().fn_type(
            &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
            false,
        );
        cg.module.add_function("free", fn_type, None)   // ← "free" hardcodé
    }
};
```

Utilise `fn_name::FREE` pour le `get_function` mais **hardcode `"free"` littéral** pour l'`add_function`. Incohérence bénigne (les deux sont `"free"`) mais fragile : si quelqu'un modifie `fn_name::FREE`, il faut penser aux deux sites.

**Fix** : utiliser `fn_name::FREE` dans les deux appels.

### 7.4. Les placeholders ne reportent aucune erreur

`hir_codegen/misc.rs:133-177` :
```rust
pub(super) fn spawn<'ctx>(cg: &mut HirCodegen<'ctx>, inner: &HirExpr) -> ... {
    let _ = super::expr::lower(cg, inner)?;
    Ok(cg.context.ptr_type(inkwell::AddressSpace::default()).const_null().into())
    // ↑ return null, aucun warning, aucune erreur
}
```

Pareil pour `lambda`, `async_block`, `await_expr`, `type_check`, `range_binary`. **Le code compile et link**, puis à l'exécution on a des comportements undefined : `spawn foo()` retourne un Future null, `await f` retourne 0, `f is MyClass` retourne false, etc.

En prod, si l'utilisateur écrit :
```axle
let f: Future<i32> = spawn compute();
let result: i32 = f.get();
```
...la valeur de `result` sera lue dans de la mémoire aléatoire.

**Fix** : chaque placeholder doit soit :
- émettre un `CodegenError::Unsupported { feature: "spawn", span }` (politique stricte)
- ou appeler une fonction runtime `__axle_unsupported(feature_name)` qui panic (politique de tolérance)

La politique stricte est préférable pour éviter le link d'un binaire cassé.

### 7.5. `this_expr` suppose `Param(0)`

`hir_codegen/aggregates.rs:86-101` :
```rust
pub(super) fn this_expr<'ctx>(cg: &HirCodegen<'ctx>, result_ty: &HirType) -> ... {
    let ptr = cg.params.get(&0)
        .copied()
        .ok_or_else(|| ...)?;
    // ...
}
```

Hardcode `0` comme ParamId. Cela marche **parce que** le builder `convert_method` réserve `ParamId(0)` pour `self` en appelant `alloc_param_id()` en premier. Mais :
- Rien dans le type ne l'exprime.
- Si demain `convert_method` change l'ordre, `this_expr` lira le mauvais paramètre silencieusement.

**Fix** : ajouter un champ `pub current_this: Option<ParamId>` sur `HirCodegen`, popupulé par `functions::emit_body` quand la fonction est une méthode. `this_expr` lit `self.current_this.ok_or(...)`.

### 7.6. Collision potentielle de `FunctionId` sur doublons

`hir_builder/mod.rs:preregister_ids`, ligne 119-121 :
```rust
ctx.functions_by_name.insert(f.name.clone(), FunctionId::new(next_fn));
next_fn += 1;
```

`HashMap::insert` **overwrite silencieusement**. Deux fonctions de même nom → la seconde prend un `FunctionId` nouveau, mais la map ne connaît que celle-là. La première fonction **existe** dans `program.functions` avec son ancien id, mais n'est plus joignable par nom. Tout appel qui devrait la cibler prend la seconde.

Le même bug existe pour `types_by_name` et les clés méthode `"Class::method"` (ligne 133+).

**Fix** (déjà recommandé par l'audit SUIT R-10) :
```rust
if ctx.functions_by_name.insert(f.name.clone(), FunctionId::new(next_fn)).is_some() {
    ctx.err(SemanticError::duplicate_function(&f.name, decl.span));
}
```

### 7.7. L'ordre de `method_ids.push(fn_id)` suppose que le pre-pass et le lowering produisent le même ordre

`type_def.rs::class_def` :
```rust
for member in &decl.members {
    match member {
        ClassMember::Method(m) => {
            let key = format!("{}::{}", decl.name, m.name);
            let fn_id = ctx.functions_by_name.get(&key).copied().expect("pre-pass registers every class method");
            let meth_id = MethodId::new(method_ids.len() as u32);
            method_ids.push(fn_id);
        }
        // ...
    }
}
```

Le `MethodId` est assigné **dans l'ordre de déclaration AST**. Le pre-pass (`mod.rs:130-152`) a lui aussi parcouru les membres dans l'ordre AST. Les deux conviennent. Mais codegen (`hir_codegen/mod.rs:175`) fait :
```rust
self.method_tables.insert(type_id.0, methods.iter().map(|m| m.0).collect());
```

où `methods: Vec<FunctionId>` est pris de `HirTypeDef::Class { methods, .. }`. Cette vec est `method_ids` du type_def, qui est dans l'ordre AST. **OK par cohérence**, mais rien ne le garantit structurellement — c'est une convention ordre-dépendante.

**Fix** (R-08 de l'audit SUIT) : ne pas dupliquer la `method_tables` côté codegen. Consulter directement `hir.types[class_id]`.

### 7.8. Les variantes mortes du HIR

Les variantes `HirExprKind::ArenaAlloc`, `HirExprKind::RefcountInc`, `HirExprKind::RefcountDec` existent dans le HIR **mais** :
- `ArenaAlloc` est émis seulement si l'AST `ExpressionKind::ArenaAllocate` existe (jamais écrit par un user, jamais inséré par une passe).
- `RefcountInc/Dec` idem : émis seulement si l'AST `ExpressionKind::RefcountIncrement/Decrement` existe (idem).

En pratique ces 3 variantes **ne sont jamais produites**. Le codegen les gère — mais en no-op (`misc.rs:27-32` pour RefcountInc/Dec, et `mem.rs:arena_alloc` = `alloc_and_construct` = même que heap/stack).

**Options** :
1. Supprimer les variantes et tout le code associé. Les réintroduire quand la Pass 6 mémoire est écrite.
2. Les garder, mais les émettre réellement depuis Pass 6 (cf. §15).

Recommandation : **option 2**, c'est le design spec. Mais tant que Pass 6 n'existe pas, ajouter un `debug_assert!` au début de `HeapAlloc` / `StackAlloc` / `ArenaAlloc` codegen qui vérifie qu'on ne passe jamais par `ArenaAlloc`.

### 7.9. `analyzer.rs` laisse tomber les erreurs du HIR builder

Ligne 331-334 :
```rust
let hir = match metadata {
    Some(m) => crate::hir_builder::build_hir_with_stdlib(&program, m).ok(),
    None => crate::hir_builder::build_hir(&program).ok(),
};
```

`.ok()` convertit `Result<HirProgram, Vec<SemanticError>>` en `Option<HirProgram>`. **Les erreurs sont jetées**. Si le HIR builder émet un diagnostic, il est perdu — l'utilisateur voit soit rien (si sema legacy n'a rien dit non plus, cas impossible en pratique) soit une erreur legacy non liée.

La roadmap liste explicitement ce bug comme « Priority 1 — blocking everything else » (`remaining.md:11-43`).

**Fix** :
```rust
let hir = match metadata {
    Some(m) => crate::hir_builder::build_hir_with_stdlib(&program, m)?,
    None    => crate::hir_builder::build_hir(&program)?,
};
let tp = TypedProgram::new(program).with_hir(hir);
```

---

# Partie II — Architecture cible

<a id="8-topologie"></a>

## 8. Nouvelle topologie des crates

### 8.1. Cible

```
                              ┌──────────────────┐
                              │   axle_common    │
                              │ Span + SourceMap │
                              │ NodeId, abi::*   │
                              └────────┬─────────┘
                                       │
         ┌─────────────┬────────────┬──┴──┬───────────┬──────────────┐
         ▼             ▼            ▼     ▼           ▼              ▼
     ┌────────┐  ┌──────────┐  ┌──────┐ │   ┌─────────────┐  ┌──────────────┐
     │ lexer  │◄─│   ast    │◄─│parser│ │   │  runtime    │  │ stdlib_macros│
     └────────┘  └──────────┘  └──────┘ │   │ real arena! │  └──────────────┘
                                        │   │ real rc!    │
                                        │   └─────────────┘
                                        │
                            ┌───────────▼────────────┐
                            │       axle_hir          │
                            │ HirExpr/Stmt/Type/...   │
                            │ HirVisitor trait        │
                            │ StdlibMetadata          │
                            │ builders + naming       │
                            └───────────┬────────────┘
                                        │
         ┌──────────────────────────────┼──────────────────────────┐
         ▼                              ▼                          ▼
    ┌──────────┐                  ┌──────────┐              ┌───────────┐
    │   sema   │                  │  memory  │              │  codegen  │
    │ AST→HIR  │──── HirProgram ─►│ CFG+safe │              │  HIR→LLVM │
    │ ownership│                  │ analysis │              │  (consume │
    │ escape   │                  └──────────┘              │   HIR +   │
    │ storage  │                                            │   meta)   │
    └──────────┘                                            └───────────┘
         │                                                       │
         └─────────────────┬─────────────────────────────────────┘
                           ▼
                    ┌──────────┐
                    │   cli    │
                    │ pipeline │
                    └──────────┘
```

### 8.2. Règles de dépendance strictes

```
axle_common    → (rien)
axle_lexer     → axle_common
axle_ast       → axle_common
axle_parser    → axle_lexer + axle_ast
axle_hir       → axle_common + axle_ast (pour Pattern et OwnershipKind uniquement)
axle_sema      → axle_common + axle_ast + axle_hir                   # produit HirProgram
axle_memory    → axle_common + axle_hir                              # consume HirProgram
axle_runtime   → axle_common                                          # standalone Rust crate
axle_stdlib    → axle_common + axle_hir + axle_parser + axle_sema + axle_codegen (build.rs uniquement)
axle_codegen   → axle_common + axle_hir                              # PAS de dep vers sema/ast
axle_cli       → tout ce qui précède
```

**Règles** :
- `axle_codegen` **ne dépend plus** d'`axle_sema` ni d'`axle_ast`. Il ne consomme qu'un `HirProgram` + un `&StdlibMetadata` passés en argument.
- `TypedProgram` **disparaît** : son contrat était « AST muté + 3 maps ». Le nouveau contrat est juste `HirProgram`. Les erreurs sema sont retournées séparément.
- `axle_memory` consomme `HirProgram` (sortie de sema) et **produit** un `HirProgram` enrichi (avec `StorageClass` résolu sur chaque alloc). Codegen reçoit cet HIR enrichi.

### 8.3. Le pipeline linéaire

```
source code
    │
    ▼ axle_parser
AstProgram
    │
    ▼ axle_sema::analyze(ast, &stdlib_meta) -> Result<HirProgram, Vec<SemanticError>>
HirProgram  (toutes allocs = HeapAlloc par défaut)
    │
    ▼ axle_memory::analyze(hir) -> Result<HirProgram, Vec<MemoryError>>
HirProgram  (allocs spécialisées : StackAlloc / ArenaAlloc / HeapAlloc selon escape analysis)
    │
    ▼ axle_codegen::compile(hir, &stdlib_meta) -> Result<Module, Vec<CodegenError>>
LLVM Module
    │
    ▼ link against runtime + stdlib
Binary
```

Chaque flèche est une fonction pure : `&input → Result<output, errs>`. Aucun état partagé, aucun singleton, aucun effet de bord.

---

<a id="9-archi-sema"></a>

## 9. Architecture sema post-refonte

### 9.1. Structure de fichiers cible

```
crates/axle_sema/src/
├── lib.rs                          # pub fn analyze(ast, &meta) -> Result<HirProgram, Vec<SemanticError>>
├── error.rs                        # SemanticError + ErrorCode
├── ctx.rs                          # SemaCtx (déplacé depuis hir_builder/)
├── scope.rs                        # ScopeEnv
├── naming_cache.rs                 # functions_by_name, types_by_name, method_tables
├── types.rs                        # resolve_type AST → HirType
│
├── pass1_declare/                  # Pré-pass : allocation des IDs (fonctions, types)
│   ├── mod.rs
│   ├── functions.rs
│   ├── classes.rs
│   ├── structs.rs
│   ├── interfaces.rs
│   ├── enums.rs
│   ├── aliases.rs
│   └── globals.rs
│
├── pass2_typecheck/                # AST → HIR (= ancien hir_builder renommé)
│   ├── mod.rs                      # dispatcher exhaustif ExpressionKind/StatementKind
│   ├── function.rs                 # convert_function → HirFunction
│   ├── type_def.rs                 # convert_type → HirTypeDef
│   ├── expr/
│   │   ├── mod.rs                  # dispatcher d'expression
│   │   ├── literals.rs
│   │   ├── identifier.rs
│   │   ├── this_expr.rs
│   │   ├── scoped_path.rs
│   │   ├── arith_binary.rs
│   │   ├── cmp_binary.rs
│   │   ├── logic_binary.rs
│   │   ├── bit_binary.rs
│   │   ├── range_binary.rs
│   │   ├── string_concat.rs
│   │   ├── unary.rs
│   │   ├── field_access.rs
│   │   ├── index_access.rs
│   │   ├── function_call.rs
│   │   ├── method_call.rs
│   │   ├── new_expr.rs             # produit HeapAlloc par défaut
│   │   ├── malloc_expr.rs
│   │   ├── struct_init.rs
│   │   ├── array_init.rs
│   │   ├── tuple_init.rs
│   │   ├── string_interp.rs
│   │   ├── lambda.rs
│   │   ├── match_expr.rs
│   │   ├── ternary.rs
│   │   ├── assignment.rs
│   │   ├── compound_assignment.rs
│   │   ├── incdec.rs
│   │   ├── cast.rs
│   │   ├── type_check.rs
│   │   ├── deref.rs
│   │   ├── addr_of.rs
│   │   ├── spawn.rs
│   │   ├── async_block.rs
│   │   ├── await_expr.rs
│   │   └── block_expr.rs
│   └── stmt/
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
│       └── unset.rs
│
├── pass3_exceptions/               # ex-pass4_exceptions, complet cette fois
│   ├── mod.rs
│   ├── throw_flow.rs               # compute les exceptions qui fuient d'un block
│   ├── catch_coverage.rs           # try/catch couvre les exceptions déclarées
│   └── propagation.rs              # throws X doit déclarer X ou catcher
│
└── tests/                          # intacts
```

**Supprimé** :
- `analyzer.rs` (monolithe)
- `analyzer/pass1_declare.rs` (repris)
- `analyzer/pass2_typecheck/*.rs` (ancienne version legacy)
- `analyzer/pass2_resolution/*.rs` (legacy)
- `analyzer/pass3_typeinfer.rs` et `pass3_typewalk.rs` (duplicent pass2)
- `analyzer/pass4_exceptions.rs` (stub — sera re-implémenté en `pass3_exceptions/`)
- `analyzer/pass5_ownership/*.rs` (déplacé dans `axle_memory`)
- `analyzer/synthesize_class_members.rs` (plus nécessaire — pass2 gère les membres directement)
- `analyzer/context.rs` (fusionné dans `ctx.rs`)
- `analyzer/builtins.rs` (déjà supprimé en pratique, on utilise `axle_hir::builtins`)
- `symbol_table.rs` (remplacé par `scope.rs` simple pour locaux + `naming_cache.rs` pour globaux)
- `types.rs` root (remplacé par `types.rs` moderne basé sur `HirType`)
- `ir/mod.rs` (les 3 maps CallGraph/FieldResolution/OwnershipMap disparaissent)

**Gain net** : ~90 fichiers → ~55 fichiers ; ~14 600 lignes → ~6 000 lignes.

### 9.2. Point d'entrée public

```rust
// crates/axle_sema/src/lib.rs
pub fn analyze(
    ast: &axle_ast::Program,
    stdlib_meta: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<axle_hir::HirProgram, Vec<SemanticError>> {
    let mut ctx = SemaCtx::new(stdlib_meta);
    pass1_declare::run(&mut ctx, ast);
    pass2_typecheck::run(&mut ctx, ast);
    pass3_exceptions::run(&mut ctx);

    if ctx.errors.is_empty() {
        #[cfg(debug_assertions)]
        ctx.program.validate_references().expect("HIR well-formed");
        Ok(ctx.program)
    } else {
        Err(ctx.errors)
    }
}
```

### 9.3. `SemaCtx` — contenu cible

```rust
pub struct SemaCtx<'meta> {
    pub program: HirProgram,                                  // construit incrémentalement
    pub errors: Vec<SemanticError>,
    pub scope: ScopeEnv,                                      // locals + params de la fn courante
    pub current_locals: Vec<HirLocal>,
    pub current_class: Option<TypeId>,
    pub current_this: Option<ParamId>,                        // NEW — plus de hardcode Param(0)
    pub naming: NamingCache,                                  // functions_by_name, types_by_name, method_tables
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    pub class_type_ids: HashSet<TypeId>,
    pub is_stdlib_module: bool,
    pub stdlib_meta: &'meta StdlibMetadata,                   // by ref, pas par clone
    // id generators :
    next_hir_node: u32,
    next_local: u32,
    next_param: u32,
}
```

### 9.4. `NamingCache` — la 3ᵉ couche nommée

```rust
pub struct NamingCache {
    pub functions_by_name: HashMap<String, FunctionId>,    // "main", "Counter::inc", ...
    pub types_by_name: HashMap<String, TypeId>,
    pub method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>,
}

impl NamingCache {
    /// Insert with duplicate check — emits Err instead of silently overwriting.
    pub fn register_function(&mut self, key: String, id: FunctionId)
        -> Result<(), SemanticError> { ... }
}
```

### 9.5. Ordre du pipeline sema

```
analyze(ast, &meta)
  │
  ├── ctx = SemaCtx::new(&meta)
  │
  ├── pass1_declare::run(&mut ctx, ast)
  │   │
  │   ├── for each decl in ast:
  │   │     ├── DeclKind::Function     → alloc FunctionId, check prelude shadow
  │   │     ├── DeclKind::Struct       → alloc TypeId, alloc FunctionId per method
  │   │     ├── DeclKind::Class        → alloc TypeId, alloc FunctionId per method/ctor/dtor
  │   │     ├── DeclKind::Interface    → alloc TypeId
  │   │     ├── DeclKind::Enum         → alloc TypeId
  │   │     ├── DeclKind::TypeAlias    → alloc TypeId
  │   │     ├── DeclKind::ImplBlock    → alloc FunctionId per method
  │   │     └── DeclKind::Variable     → alloc GlobalId (futur)
  │   │
  │   └── check_no_cycles_in_class_inheritance()
  │
  ├── pass2_typecheck::run(&mut ctx, ast)
  │   │
  │   ├── for each top-level decl in ast:
  │   │     ├── function::convert           → push HirFunction
  │   │     ├── type_def::convert_struct    → push HirTypeDef::Struct + field_layouts
  │   │     ├── type_def::convert_class     → push HirTypeDef::Class + field_layouts + method_tables
  │   │     │    + for each method/ctor/dtor, push HirFunction
  │   │     ├── type_def::convert_interface → push HirTypeDef::Interface
  │   │     ├── type_def::convert_enum      → push HirTypeDef::Enum
  │   │     ├── type_def::convert_alias     → push HirTypeDef::Alias
  │   │     └── impl_block::convert         → push HirFunctions, extend method_tables
  │   │
  │   └── (locals et HirNodeIds alloués à la volée via ctx.alloc_*)
  │
  ├── pass3_exceptions::run(&mut ctx)
  │   │
  │   ├── for each HirFunction in program:
  │   │     ├── flow = throw_flow::compute(&f)    → Set<HirType> des exceptions pouvant fuire
  │   │     └── for each call site in f.body:
  │   │           ├── if call throws X not in catchers/declaring throws:
  │   │           │     ctx.err(SemanticError::UnhandledException(X, span))
  │   │           └── if catcher covers unreachable exception: warn
  │   │
  │   └── verify catch blocks catch at least one declared throw
  │
  └── return ctx.program or ctx.errors
```

### 9.6. Pass 3 exceptions — vrai, pas stub

Aujourd'hui `pass4_exceptions.rs` est `Ok(())`. Le remplacement :

```rust
// pass3_exceptions/throw_flow.rs
pub fn compute_throw_set(f: &HirFunction) -> HashSet<HirType> {
    let mut v = ThrowCollector::default();
    v.visit_function(f);
    v.throws
}

#[derive(Default)]
struct ThrowCollector { throws: HashSet<HirType> }
impl HirVisitor for ThrowCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Throw(e) = &stmt.kind {
            self.throws.insert(e.ty.clone());
        }
        if let HirStmtKind::TryCatch { try_block, catches } = &stmt.kind {
            // walk try; exclude catch types from propagation
            let caught: HashSet<_> = catches.iter().map(|c| c.exception_ty.clone()).collect();
            let mut sub = Self::default();
            for s in &try_block.stmts { sub.visit_stmt(s); }
            self.throws.extend(sub.throws.difference(&caught).cloned());
            for c in catches { sub.throws.clear(); self.visit_block(&c.body); self.throws.extend(sub.throws.drain()); }
            return;
        }
        walk_hir_stmt(self, stmt);  // le visiteur générique
    }
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Call { target, .. } = &e.kind {
            // Lookup la signature du callee et union ses throws
            // via ctx (passé en paramètre du visiteur)
        }
        walk_hir_expr(self, e);
    }
}

// pass3_exceptions/mod.rs
pub fn run(ctx: &mut SemaCtx) {
    // Étape 1 — pour chaque fonction, calculer throw set
    let throw_sets: HashMap<FunctionId, HashSet<HirType>> =
        ctx.program.functions.iter().map(|f| (f.id, compute_throw_set(f))).collect();
    // Étape 2 — vérifier que chaque fonction déclare au moins les throws qu'elle propage
    for f in &ctx.program.functions {
        let declared: HashSet<_> = f.throws.iter().cloned().collect();
        let actual = &throw_sets[&f.id];
        for x in actual.difference(&declared) {
            ctx.errors.push(SemanticError::UndeclaredException {
                func: f.name.clone(),
                exception: x.clone(),
                span: f.span,
            });
        }
    }
}
```

---

<a id="10-archi-codegen"></a>

## 10. Architecture codegen post-refonte

### 10.1. Structure de fichiers cible

```
crates/axle_codegen/src/
├── lib.rs                          # pub fn compile(hir, &meta, target?) -> Result<Module, ...>
├── compiler.rs                     # Compiler builder (stable)
├── target.rs                       # TargetSpec (inchangé)
├── error.rs                        # CodegenError + impl From<BuilderError>
├── labels.rs                       # NEW — toutes les chaînes LLVM-label centralisées
├── abi_resolver.rs                 # NEW — wrap axle_common::abi + StdlibMetadata pour dynamiser
│
├── emit/                           # remplace hir_codegen/
│   ├── mod.rs                      # HirCodegen carrier struct + compile() 3 passes
│   ├── types.rs                    # HirType → BasicTypeEnum (inchangé)
│   ├── decl_types.rs               # déclarer les struct/class LLVM types
│   ├── functions.rs                # declare + emit_body
│   ├── scope.rs                    # locals/params ptrs (pas globals yet)
│   │
│   ├── expr/
│   │   ├── mod.rs                  # dispatcher exhaustif HirExprKind
│   │   ├── literals.rs             # int/float/bool/char/string/null
│   │   ├── locals.rs               # Local, Param, Field, Index, ScopedPath
│   │   ├── this_expr.rs            # via ctx.current_this
│   │   ├── arith.rs                # ArithBinary
│   │   ├── cmp.rs                  # CmpBinary
│   │   ├── logic.rs                # LogicBinary (short-circuit)
│   │   ├── bit.rs                  # BitBinary
│   │   ├── range.rs                # RangeBinary
│   │   ├── string_concat.rs        # via abi_resolver.resolve(InternalRole::StringConcat)
│   │   ├── unary.rs                # Unary + IncDec
│   │   ├── calls.rs                # Call dispatcher : Function/Method/Builtin/Constructor/Lambda
│   │   ├── builtins.rs             # print/println/exit/sleep/now via abi_resolver
│   │   ├── allocation.rs           # HeapAlloc / ArenaAlloc / StackAlloc (3 impls différentes !)
│   │   ├── malloc.rs               # MallocArray
│   │   ├── struct_init.rs
│   │   ├── array_tuple.rs          # ArrayInit, TupleInit
│   │   ├── control.rs              # If-expr, Ternary, Block-expr, Match
│   │   ├── assign.rs               # Assign, Compound, AddrOf, Deref + lvalue_ptr
│   │   ├── cast.rs                 # Cast
│   │   ├── type_check.rs           # TypeCheck (RTTI)
│   │   ├── refcount.rs             # RefcountInc/Dec via abi_resolver
│   │   ├── async.rs                # Spawn / AsyncBlock / Await via abi_resolver
│   │   └── lambda.rs               # Lambda (closure struct + body emission)
│   │
│   └── stmt/
│       ├── mod.rs                  # dispatcher HirStmtKind
│       ├── control.rs              # If / While / DoWhile / ForLoop / Break / Continue
│       ├── iterators.rs            # ForOf / ForIn
│       ├── switch.rs               # Switch
│       ├── exceptions.rs           # Throw / TryCatch / TryResources
│       ├── misc.rs                 # Defer / Free / SuperCall / Synchronized / Unset
│       ├── var_decl.rs
│       └── return_stmt.rs
│
├── binary/
│   └── mod.rs                      # inchangé : ir_to_binary, module_to_binary
│
└── runtime_decl/                   # NEW — déclarations LLVM des fonctions runtime
    ├── mod.rs                      # declare_runtime_functions(ctx, &meta)
    ├── arena.rs                    # arena_allocate / arena_reset
    ├── refcount.rs                 # refcount_increment / refcount_decrement
    ├── exception.rs                # axle_throw
    └── stdlib_ffi.rs               # via StdlibMetadata : pour chaque native fn, declare extern
```

### 10.2. Point d'entrée public

```rust
// crates/axle_codegen/src/lib.rs
pub fn compile(
    hir: &axle_hir::HirProgram,
    stdlib_meta: &axle_hir::stdlib_metadata::StdlibMetadata,
    target: Option<TargetSpec>,
) -> Result<Module<'static>, Vec<CodegenError>> {
    let context = Context::create();
    let mut cg = HirCodegen::new(&context, /* module_name */);
    cg.set_target(target);
    cg.compile(hir, stdlib_meta)?;
    Ok(cg.into_module())
}
```

Plus de `TypedProgram`. Plus de `compile_to_ir` vs `compile_to_binary` vs `compile_hir_to_*` — **une seule API** + un `module_to_binary` qui prend le `Module`.

### 10.3. `HirCodegen` — état cible

```rust
pub struct HirCodegen<'ctx, 'meta> {
    pub context: &'ctx Context,
    pub module: Module<'ctx>,
    pub builder: Builder<'ctx>,

    pub stdlib_meta: &'meta StdlibMetadata,
    pub abi: AbiResolver<'meta>,                  // NEW
    pub type_mapper: HirTypeMapper<'ctx>,
    pub labels: LabelFactory,                     // NEW

    pub functions: Vec<FunctionValue<'ctx>>,      // indexed by FunctionId.0
    pub string_globals: HashMap<StringId, GlobalValue<'ctx>>,
    pub locals: HashMap<LocalId, PointerValue<'ctx>>,
    pub params: HashMap<ParamId, PointerValue<'ctx>>,
    pub loop_stack: Vec<LoopContext<'ctx>>,
    pub defer_stack: Vec<Vec<DeferAction<'ctx>>>, // NEW — pour defer/drop cleanups
    pub current_this: Option<ParamId>,            // NEW
    pub current_function_ret: Option<HirType>,    // NEW — pour emit_default_return

    // Plus de `constructors: HashMap<u32, usize>`
    // Plus de `method_tables: HashMap<u32, Vec<u32>>`
    // Les deux deviennent des lookups via `hir.types[class].methods`
}
```

### 10.4. Les 3 stratégies d'allocation — **vraiment distinctes**

```rust
// emit/expr/allocation.rs
pub fn lower_heap_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let size = cg.type_mapper.size_of(ty)?;
    // 1. malloc(size)
    let malloc = cg.abi.resolve_runtime(fn_name::MALLOC)?;
    let size_v = cg.context.i64_type().const_int(size, false);
    let ptr = cg.builder.build_call(malloc, &[size_v.into()], cg.labels.heap_alloc())?
        .try_as_basic_value().left().unwrap().into_pointer_value();

    // 2. memset zéro
    cg.emit_memset_zero(ptr, size)?;

    // 3. appel ctor (via method_table sur hir.types[ty])
    cg.emit_constructor_call(ty, ptr, args)?;

    // 4. refcount_increment si shared<T>
    // (décidé par Pass 6 memory qui a remplacé HeapAlloc par HeapSharedAlloc au besoin)

    Ok(ptr.into())
}

pub fn lower_arena_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    ty: TypeId,
    args: &[HirExpr],
    arena: ArenaId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let size = cg.type_mapper.size_of(ty)?;
    // 1. axle_arena_allocate(size)
    let aalloc = cg.abi.resolve_runtime(fn_name::ARENA_ALLOCATE)?;
    let size_v = cg.context.i64_type().const_int(size, false);
    let ptr = cg.builder.build_call(aalloc, &[size_v.into()], cg.labels.arena_alloc())?
        .try_as_basic_value().left().unwrap().into_pointer_value();

    // 2. memset zéro (optionnel — l'arena peut pré-zéro au reset)
    cg.emit_memset_zero(ptr, size)?;

    // 3. appel ctor
    cg.emit_constructor_call(ty, ptr, args)?;

    // 4. Pas de refcount : arena_reset() libère tout en bloc

    let _ = arena;  // ArenaId unique pour l'instant
    Ok(ptr.into())
}

pub fn lower_stack_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // 1. alloca LLVM (mem2reg le promeut en registre si possible)
    let llvm_ty = cg.type_mapper.user_type(ty)?;
    let ptr = cg.builder.build_alloca(llvm_ty, cg.labels.stack_alloc())?;

    // 2. zero-init
    cg.builder.build_store(ptr, llvm_ty.const_zero())?;

    // 3. ctor
    cg.emit_constructor_call(ty, ptr, args)?;

    // 4. Pas de cleanup : stack se dépile à la sortie de la fonction

    Ok(ptr.into())
}
```

**Trois implémentations vraiment différentes**, **trois chemins runtime distincts** (malloc/arena/stack), **une seule entrée qui choisit** : le HIR lui-même (variante `HeapAlloc` vs `ArenaAlloc` vs `StackAlloc`). Pass 6 mémoire (§15) fait ce choix.

### 10.5. Les placeholders stricts

Plus de no-op silencieux. Chaque lowerer non implémenté émet une erreur :

```rust
// emit/expr/async.rs
pub fn lower_spawn<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Vrai spawn via runtime
    let spawn_fn = cg.abi.resolve_runtime(fn_name::SPAWN)?;
    let fn_ptr = cg.emit_lambda_capture_for_spawn(inner)?;   // callable-ify
    let future = cg.builder.build_call(spawn_fn, &[fn_ptr.into()], "spawn")?
        .try_as_basic_value().left().unwrap();
    Ok(future)
}
```

Si `emit_lambda_capture_for_spawn` n'est pas prêt :
```rust
return Err(CodegenError::Unsupported {
    feature: "spawn",
    reason: "lambda capture not implemented",
    span,
});
```

Pas de null silencieux. **Le binaire ne link pas plutôt qu'il ne link cassé.**

### 10.6. Le match dispatcher cible

Avec les payloads regroupés dans des structs ou avec destructuration minimale dans chaque arm :

```rust
// emit/expr/mod.rs
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn lower_expr(&mut self, e: &HirExpr) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &e.kind {
            // Leaves
            HirExprKind::IntLiteral(v)        => literals::lower_int(self, *v, &e.ty),
            HirExprKind::FloatLiteral(v)      => literals::lower_float(self, *v, &e.ty),
            HirExprKind::BoolLiteral(b)       => literals::lower_bool(self, *b),
            HirExprKind::CharLiteral(c)       => literals::lower_char(self, *c),
            HirExprKind::StringLiteral(id)    => literals::lower_string(self, *id),
            HirExprKind::NullLiteral          => literals::lower_null(self),
            // Variables
            HirExprKind::Local(id)            => locals::load_local(self, *id, &e.ty),
            HirExprKind::Param(id)            => locals::load_param(self, *id, &e.ty),
            HirExprKind::Field(f)             => locals::load_field(self, f, &e.ty),
            HirExprKind::Index(i)             => locals::load_index(self, i, &e.ty),
            HirExprKind::ScopedPath(p)        => locals::load_scoped(self, p),
            HirExprKind::This                 => this_expr::load(self, &e.ty),
            // Operators
            HirExprKind::ArithBinary(b)       => arith::lower(self, b, &e.ty),
            HirExprKind::CmpBinary(b)         => cmp::lower(self, b),
            HirExprKind::LogicBinary(b)       => logic::lower(self, b),
            HirExprKind::BitBinary(b)         => bit::lower(self, b),
            HirExprKind::RangeBinary(b)       => range::lower(self, b),
            HirExprKind::StringConcat(parts)  => string_concat::lower(self, parts),
            HirExprKind::Unary(u)             => unary::lower(self, u, &e.ty),
            // Calls
            HirExprKind::Call(c)              => calls::lower(self, c, &e.ty),
            // Allocations
            HirExprKind::HeapAlloc(a)         => allocation::heap(self, a),
            HirExprKind::ArenaAlloc(a)        => allocation::arena(self, a),
            HirExprKind::StackAlloc(a)        => allocation::stack(self, a),
            HirExprKind::MallocArray(a)       => malloc::lower(self, a),
            HirExprKind::StructInit(s)        => struct_init::lower(self, s),
            HirExprKind::ArrayInit(a)         => array_tuple::array(self, a, &e.ty),
            HirExprKind::TupleInit(t)         => array_tuple::tuple(self, t, &e.ty),
            // Control
            HirExprKind::Block(b)             => control::block(self, b),
            HirExprKind::If(i)                => control::if_expr(self, i, &e.ty),
            HirExprKind::Ternary(t)           => control::ternary(self, t, &e.ty),
            HirExprKind::Match(m)             => control::match_expr(self, m, &e.ty),
            // Assignment
            HirExprKind::Assign(a)            => assign::assign(self, a),
            HirExprKind::Compound(c)          => assign::compound(self, c, &e.ty),
            HirExprKind::IncDec(d)            => assign::inc_dec(self, d, &e.ty),
            // Memory
            HirExprKind::Deref(p)             => assign::deref(self, p, &e.ty),
            HirExprKind::AddrOf(p)            => assign::addr_of(self, p),
            HirExprKind::RefcountInc(p)       => refcount::inc(self, p),
            HirExprKind::RefcountDec(p)       => refcount::dec(self, p),
            // Casts
            HirExprKind::Cast(c)              => cast::lower(self, c),
            HirExprKind::TypeCheck(t)         => type_check::lower(self, t),
            // Concurrency
            HirExprKind::Spawn(e)             => async_expr::spawn(self, e),
            HirExprKind::AsyncBlock(b)        => async_expr::async_block(self, b),
            HirExprKind::Await(a)             => async_expr::await_expr(self, a, &e.ty),
            // Lambda
            HirExprKind::Lambda(id)           => lambda::lower(self, *id),
            // Error node
            HirExprKind::Error => Err(CodegenError::UnexpectedErrorNode { span: e.span }),
        }
    }
}
```

**Chaque arm = une ligne.** Le pattern `cg.alloc_...` implicite. Les payloads sont des structs : `HirFieldExpr { receiver, index, origin }`, `HirHeapAlloc { ty, args }`, etc.

### 10.7. Trois passes de compilation — ordre strict

```rust
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn compile(&mut self, hir: &HirProgram, meta: &'meta StdlibMetadata) -> Result<(), Vec<CodegenError>> {
        #[cfg(debug_assertions)]
        hir.validate_references().map_err(|_| vec![CodegenError::MalformedHir])?;

        // Pass A — déclarations runtime et stdlib
        runtime_decl::declare_runtime_functions(self)?;       // malloc, free, arena_*, refcount_*, axle_throw
        runtime_decl::declare_stdlib_ffi(self, meta)?;        // __axle_stdlib_io_println, etc.

        // Pass B — déclarer toutes les structures LLVM des types user
        decl_types::declare_all(self, hir)?;

        // Pass C — déclarer toutes les signatures de fonction
        for f in &hir.functions {
            functions::declare(self, f)?;
        }

        // Pass D — émettre les corps
        for (i, f) in hir.functions.iter().enumerate() {
            if f.is_native { continue; }   // native = extern only
            functions::emit_body(self, i, f)?;
        }

        // Pass E — émettre les bodies des lambdas
        for lambda in &hir.lambdas {
            lambda::emit_body(self, lambda)?;
        }

        // Pass F — vérifier le module
        #[cfg(debug_assertions)]
        self.module.verify().map_err(|e| vec![CodegenError::LlvmError { message: e.to_string() }])?;

        Ok(())
    }
}
```

---

<a id="11-runtime-arena"></a>

## 11. Runtime arena/refcount — implémentation réelle

C'est le cœur de la valeur ajoutée d'Axle. Voici le design complet.

### 11.1. Arena bump allocator thread-local

Fichier cible : `axle_runtime/src/arena.rs` (nouveau).

```rust
//! Thread-local bump allocator.
//!
//! Each thread has its own `ArenaState` containing a linked list of
//! `ArenaChunk`s (each 64 KiB by default). Allocations bump a pointer
//! forward in the current chunk; on overflow, a new chunk is mmap'd.
//!
//! `arena_reset()` returns all chunks to the free-list (kept for
//! reuse to avoid re-mmapping on every request cycle — critical for
//! the 100k req/s target).

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;
use std::ptr;

const CHUNK_SIZE: usize = 64 * 1024;   // 64 KiB

struct ArenaChunk {
    ptr: *mut u8,          // start of memory
    layout: Layout,
    cursor: usize,         // next free offset within chunk
}

impl ArenaChunk {
    fn new() -> Self {
        let layout = Layout::from_size_align(CHUNK_SIZE, 16).unwrap();
        let ptr = unsafe { alloc(layout) };
        assert!(!ptr.is_null(), "arena: OOM allocating chunk");
        ArenaChunk { ptr, layout, cursor: 0 }
    }

    /// Try to allocate `size` bytes (aligned to 8) from this chunk.
    /// Returns `None` if the chunk is full.
    fn try_alloc(&mut self, size: usize) -> Option<*mut u8> {
        let aligned = (self.cursor + 7) & !7;
        if aligned + size > self.layout.size() { return None; }
        let p = unsafe { self.ptr.add(aligned) };
        self.cursor = aligned + size;
        Some(p)
    }

    fn reset(&mut self) { self.cursor = 0; }
}

impl Drop for ArenaChunk {
    fn drop(&mut self) {
        unsafe { dealloc(self.ptr, self.layout); }
    }
}

#[derive(Default)]
struct ArenaState {
    chunks: Vec<ArenaChunk>,      // currently-in-use chunks
    freelist: Vec<ArenaChunk>,    // reset'd chunks ready for reuse
    active: usize,                // index of chunk being filled (in `chunks`)
}

thread_local! {
    static ARENA: RefCell<ArenaState> = RefCell::new(ArenaState::default());
}

#[no_mangle]
pub extern "C" fn axle_arena_allocate(size: usize) -> *mut u8 {
    if size == 0 { return ptr::null_mut(); }
    if size > CHUNK_SIZE { return handle_big_alloc(size); }  // fallback malloc for huge objects

    ARENA.with(|arena| {
        let mut state = arena.borrow_mut();
        // Try the active chunk first
        if state.chunks.is_empty() {
            let chunk = state.freelist.pop().unwrap_or_else(ArenaChunk::new);
            state.chunks.push(chunk);
            state.active = 0;
        }
        let idx = state.active;
        if let Some(p) = state.chunks[idx].try_alloc(size) {
            return p;
        }
        // Current chunk full: get a new one
        let chunk = state.freelist.pop().unwrap_or_else(ArenaChunk::new);
        state.chunks.push(chunk);
        state.active = state.chunks.len() - 1;
        state.chunks[state.active].try_alloc(size).expect("fresh chunk must fit one alloc")
    })
}

#[no_mangle]
pub extern "C" fn axle_arena_reset() {
    ARENA.with(|arena| {
        let mut state = arena.borrow_mut();
        // Move every currently-in-use chunk back to the freelist after reset.
        while let Some(mut ch) = state.chunks.pop() {
            ch.reset();
            state.freelist.push(ch);
        }
        state.active = 0;
    })
}

fn handle_big_alloc(size: usize) -> *mut u8 {
    // For now delegate to malloc — future work can use mmap + track
    // for arena_reset via a side vec of `(ptr, layout)`.
    let layout = Layout::from_size_align(size, 16).unwrap();
    unsafe { alloc(layout) }
}
```

### 11.2. Refcount atomique

Fichier : `axle_runtime/src/refcount.rs` (nouveau).

```rust
//! Reference-counted heap allocations for `shared<T>` values.
//!
//! Layout: every shared object is allocated with a 16-byte header
//! preceding its data:
//!   bytes 0..8   — strong count (u64, atomic)
//!   bytes 8..16  — weak count   (u64, atomic, not yet used)
//!   bytes 16..   — user data
//!
//! `axle_shared_alloc(size)` returns a pointer to the *user data*,
//! not the header. Codegen emits `inc/dec` via:
//!   fn axle_refcount_increment(user_ptr) {
//!     (*((user_ptr - 16) as *mut u64)).atomic_add(1);
//!   }
//!   fn axle_refcount_decrement(user_ptr) {
//!     if atomic_sub(&(...)) == 0 {
//!         call the class's __dtor via fnptr stored elsewhere or
//!         via a destructor registry keyed by type id;
//!         then free the backing memory.
//!     }
//!   }

use std::alloc::{alloc, dealloc, Layout};
use std::sync::atomic::{AtomicU64, Ordering};

const HEADER_SIZE: usize = 16;

#[repr(C)]
struct Header {
    strong: AtomicU64,
    weak: AtomicU64,
}

fn layout_for(size: usize) -> Layout {
    Layout::from_size_align(HEADER_SIZE + size, 16).unwrap()
}

#[no_mangle]
pub extern "C" fn axle_shared_alloc(size: usize) -> *mut u8 {
    if size == 0 { return std::ptr::null_mut(); }
    let layout = layout_for(size);
    let mem = unsafe { alloc(layout) };
    assert!(!mem.is_null(), "shared_alloc OOM");
    unsafe {
        let header = mem as *mut Header;
        (*header).strong.store(1, Ordering::Release);
        (*header).weak.store(0, Ordering::Release);
        mem.add(HEADER_SIZE)
    }
}

#[no_mangle]
pub extern "C" fn axle_refcount_increment(user_ptr: *mut u8) {
    if user_ptr.is_null() { return; }
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        (*header).strong.fetch_add(1, Ordering::AcqRel);
    }
}

/// Returns 1 if the object was dropped (caller must invoke dtor and free).
/// Returns 0 otherwise.
#[no_mangle]
pub extern "C" fn axle_refcount_decrement(user_ptr: *mut u8) -> i32 {
    if user_ptr.is_null() { return 0; }
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        let prev = (*header).strong.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            // Last strong ref — caller must invoke dtor before calling
            // axle_shared_free.
            1
        } else {
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn axle_shared_free(user_ptr: *mut u8, size: usize) {
    if user_ptr.is_null() { return; }
    unsafe {
        let mem = user_ptr.sub(HEADER_SIZE);
        dealloc(mem, layout_for(size));
    }
}
```

### 11.3. Intégration codegen — le chemin `HeapShared`

Quand Pass 6 détecte qu'un `new X()` est stocké dans une collection (`list.push(new X())`) ou que la variable est qualifiée `shared<X>`, il remplace `HeapAlloc` par `HeapAlloc` avec un flag `shared: true` (ou par une nouvelle variante `SharedAlloc`). Le codegen émet alors :

```rust
pub fn lower_shared_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let size = cg.type_mapper.size_of(ty)?;
    let f = cg.abi.resolve_runtime(fn_name::SHARED_ALLOC)?;
    let size_v = cg.context.i64_type().const_int(size, false);
    let ptr = cg.builder.build_call(f, &[size_v.into()], cg.labels.shared_alloc())?
        .try_as_basic_value().left().unwrap().into_pointer_value();
    cg.emit_memset_zero(ptr, size)?;
    cg.emit_constructor_call(ty, ptr, args)?;
    // strong count déjà à 1 du alloc, pas besoin d'inc ici
    Ok(ptr.into())
}
```

Le `HirExprKind::RefcountInc(inner)` devient :
```rust
pub fn lower_refcount_inc<'ctx>(cg, inner) -> Result<..., _> {
    let p = cg.lower_expr(inner)?;
    let rc_inc = cg.abi.resolve_runtime(fn_name::REFCOUNT_INC)?;
    cg.builder.build_call(rc_inc, &[p.into()], cg.labels.rc_inc())?;
    Ok(p)  // inc retourne la même valeur — chaining
}
```

### 11.4. `AbiResolver` — centralisation ABI + meta

Fichier : `axle_codegen/src/abi_resolver.rs` (nouveau).

```rust
pub struct AbiResolver<'meta> {
    stdlib: &'meta StdlibMetadata,
    // Cache : role -> already-resolved LLVM symbol for this compilation unit
    cache: RefCell<HashMap<InternalRole, &'meta str>>,
}

impl<'meta> AbiResolver<'meta> {
    pub fn new(stdlib: &'meta StdlibMetadata) -> Self {
        Self { stdlib, cache: Default::default() }
    }

    /// Resolve a runtime symbol (declared in axle_common::abi::RUNTIME_FUNCTIONS).
    pub fn resolve_runtime(&self, axle_name: &str) -> Result<&'static str, CodegenError> {
        axle_common::abi::RUNTIME_FUNCTIONS.iter()
            .find(|f| f.axle_name == axle_name)
            .map(|f| f.llvm_symbol)
            .ok_or_else(|| CodegenError::UnknownRuntimeFn { name: axle_name.to_string() })
    }

    /// Resolve a stdlib role — returns the fully-mangled FFI symbol.
    pub fn resolve_internal(&self, role: InternalRole) -> Result<&'meta str, CodegenError> {
        if let Some(sym) = self.cache.borrow().get(&role) { return Ok(*sym); }
        let fn_export = self.stdlib.lookup_internal(role)
            .ok_or(CodegenError::MissingInternal { role })?;
        let sym = fn_export.ffi_symbol.as_deref()
            .ok_or(CodegenError::NonNativeInternal { role })?;
        self.cache.borrow_mut().insert(role, sym);
        Ok(sym)
    }

    /// Resolve an arbitrary stdlib function by `(module, name)`.
    pub fn resolve_stdlib(&self, module: &str, name: &str) -> Result<&'meta str, CodegenError> {
        self.stdlib.lookup_function(module, name)
            .and_then(|f| f.ffi_symbol.as_deref())
            .ok_or_else(|| CodegenError::UnknownStdlibFn {
                module: module.to_string(), name: name.to_string()
            })
    }
}
```

Tout le codegen consulte `cg.abi.resolve_*()`. Plus aucun `mod_path::IO` en dur, plus aucun `STRING_CONCAT_INTERNAL` en dur.

### 11.5. Les symboles runtime à ajouter dans `abi.rs`

```rust
// axle_common/src/abi.rs — additions
pub mod fn_name {
    // déjà présent : PRINT, PRINTLN, EXIT, SLEEP, NOW, FREE, AXLE_THROW, MALLOC, STRING_CONCAT_INTERNAL...
    // À ajouter :
    pub const ARENA_ALLOCATE: &str = "__arena_allocate";  // user name (rare — surtout interne)
    pub const ARENA_RESET: &str = "__arena_reset";
    pub const SHARED_ALLOC: &str = "__shared_alloc";
    pub const SHARED_FREE: &str = "__shared_free";
    pub const REFCOUNT_INC: &str = "__refcount_increment";
    pub const REFCOUNT_DEC: &str = "__refcount_decrement";
    pub const SPAWN: &str = "__spawn";
    pub const FUTURE_GET: &str = "__future_get";
}

pub mod symbol {
    pub const ARENA_ALLOCATE: &str = "axle_arena_allocate";
    pub const ARENA_RESET: &str = "axle_arena_reset";
    pub const SHARED_ALLOC: &str = "axle_shared_alloc";
    pub const SHARED_FREE: &str = "axle_shared_free";
    pub const REFCOUNT_INC: &str = "axle_refcount_increment";
    pub const REFCOUNT_DEC: &str = "axle_refcount_decrement";
    pub const SPAWN: &str = "__axle_spawn";
    pub const FUTURE_GET: &str = "__axle_future_get";
    pub const THROW: &str = "__axle_throw";      // existe déjà
}

// Dans RUNTIME_FUNCTIONS, ajouter les entrées correspondantes avec
// leurs signatures exactes (ParamTy / ReturnTy).
```

### 11.6. Fix des noms incohérents

Actuellement :
- `fn_name::AXLE_THROW = "axle_throw"` (lvl C)
- `symbol::THROW = "__axle_throw"` (lvl LLVM)

Le codegen `misc.rs:371` déclare un `add_function("axle_throw", ...)` mais le runtime exporte `__axle_throw`. **Symbole non résolu à link.**

Correction : un seul nom cohérent.
```rust
// axle_common/src/abi.rs
pub mod fn_name {
    pub const THROW: &str = "__axle_throw";   // même nom runtime et codegen
}
pub mod symbol {
    pub const THROW: &str = "__axle_throw";   // identique
}
```

Et dans le codegen :
```rust
let throw_fn = cg.abi.resolve_runtime(fn_name::THROW)?;
```

---

<a id="12-stdlib-dyn"></a>

## 12. Stdlib dynamique — contrat complet

### 12.1. L'objectif

Zéro chaîne stdlib hardcodée dans le compilateur (hors de `axle_common::abi` qui les définit comme constantes). Le compilateur lit tout depuis `StdlibMetadata`.

### 12.2. Les rôles à ajouter à `InternalRole`

```rust
// axle_hir/src/stdlib_metadata.rs — InternalRole étendu
pub enum InternalRole {
    // Déjà présents :
    SpawnTask, AwaitFuture, MakeAsyncFuture,
    StringConcat, StringifyAndConcat,
    ArrayIndexGet, ArrayIndexSet,
    RangeExclusive, RangeInclusive,

    // À ajouter :
    Throw,                        // codegen: lower_throw
    Free,                         // codegen: lower_free
    ArenaAllocate,                // codegen: lower_arena_alloc (runtime, pas stdlib)
    ArenaReset,                   // codegen: end of request scope
    SharedAllocate,               // codegen: lower_shared_alloc
    SharedFree,                   // codegen: drop last refcount
    RefcountIncrement,            // codegen: lower_refcount_inc
    RefcountDecrement,            // codegen: lower_refcount_dec
    FutureGet,                    // codegen: lower_await (phase 2)

    // Format helpers appelés par print/println :
    IntToString,
    FloatToString,
    BoolToString,
    CharToString,

    // Runtime exception plumbing :
    ExceptionNew,                 // constructeur d'IOException etc.
}
```

### 12.3. Comment `stdlib_meta.bin` est rempli

Dans `axle_stdlib/build.rs`, ajouter :

```rust
// Après avoir parsé/compilé les .axle de la stdlib
fn populate_internal_functions(meta: &mut StdlibMetadata) {
    use axle_hir::stdlib_metadata::{InternalRole, QualifiedName};
    // Hardcoded dans la stdlib — c'est la stdlib qui décide d'où vient chaque role,
    // pas le compilateur.
    meta.internal_functions.insert(InternalRole::StringConcat,
        QualifiedName::new("std/io", "__string_concat"));
    meta.internal_functions.insert(InternalRole::SpawnTask,
        QualifiedName::new("std/concurrent", "__spawn_task"));
    meta.internal_functions.insert(InternalRole::AwaitFuture,
        QualifiedName::new("std/concurrent", "__await_future"));
    meta.internal_functions.insert(InternalRole::ArrayIndexGet,
        QualifiedName::new("std/collections", "__array_index_get"));
    // ... etc.
}
```

**Note** : ces mappings sont hardcodés dans le `build.rs` de la **stdlib**, pas dans le compilateur. C'est la stdlib qui dit « le role StringConcat est servi par std/io::__string_concat ». Le compilateur lit et applique.

### 12.4. Comment le compilateur consomme

```rust
// axle_codegen/src/emit/expr/string_concat.rs
pub fn lower<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // 1. Lower chaque part en `String`
    let string_values: Vec<BasicValueEnum> = parts.iter()
        .map(|p| cg.coerce_to_string(p))
        .collect::<Result<_, _>>()?;

    // 2. Résoudre le symbole via l'ABI
    let concat_sym = cg.abi.resolve_internal(InternalRole::StringConcat)?;

    // 3. Déclarer la fonction LLVM si pas encore
    let concat_fn = cg.module.get_function(concat_sym)
        .unwrap_or_else(|| cg.declare_string_concat_fn(concat_sym));

    // 4. Appeler
    let args: Vec<_> = string_values.iter().map(|v| (*v).into()).collect();
    let result = cg.builder.build_call(concat_fn, &args, cg.labels.string_concat())?;
    Ok(result.try_as_basic_value().left().unwrap())
}
```

**Aucune chaîne `"std/io"` ni `"__string_concat"` dans ce fichier.** Tout vient de `cg.abi.resolve_internal(InternalRole::StringConcat)`.

### 12.5. Migration des sites actuels

Inventaire des conversions :

| Site actuel | Après |
|-------------|-------|
| `stdlib_symbol::mangle(mod_path::IO, fn_name::STRING_CONCAT_INTERNAL)` | `cg.abi.resolve_internal(InternalRole::StringConcat)?` |
| `stdlib_symbol::mangle(mod_path::SYSTEM, "exit")` | `cg.abi.resolve_stdlib("std/system", "exit")?` OU `cg.abi.resolve_internal(InternalRole::Exit)?` |
| `add_function(fn_name::AXLE_THROW, ...)` | `cg.abi.resolve_internal(InternalRole::Throw)?` OU `cg.abi.resolve_runtime(fn_name::THROW)?` selon qu'on passe par stdlib ou runtime direct |
| `add_function("free", ...)` | `cg.abi.resolve_runtime(fn_name::FREE)?` |

### 12.6. Tests de dynamisme

Un test end-to-end :
```rust
#[test]
fn stdlib_concat_routed_via_metadata() {
    let mut meta = StdlibMetadata::empty();
    // On redirige StringConcat vers un module FICTIF
    meta.internal_functions.insert(InternalRole::StringConcat,
        QualifiedName::new("test/alt", "__concat_alt"));
    // Idem dans modules :
    let mut alt = StdlibModule { path: "test/alt".into(), hir: HirModuleExport::default() };
    alt.hir.functions.push(HirFunctionExport {
        name: "__concat_alt".into(),
        ffi_symbol: Some("custom_concat_sym".into()),
        // ... autres champs
    });
    meta.modules.push(alt);

    let hir = build_simple_string_concat_hir();
    let module = axle_codegen::compile(&hir, &meta, None).unwrap();
    // Le module doit contenir un appel à `custom_concat_sym`, pas à
    // `__axle_stdlib_io___string_concat`.
    assert!(module.to_string().contains("custom_concat_sym"));
}
```

Ce test **prouve** que le routage est 100 % data-driven. Si le hardcode ré-apparaît, ce test casse.

---

# Partie III — Plan algorithmique

<a id="13-arbre-sema"></a>

## 13. Arbre d'appel complet — sema

Chaque branche de l'AST routée vers un thème isolé. **Aucun wildcard**, le match Rust force la complétude.

```
axle_sema::analyze(ast, &meta)
│
├── SemaCtx::new(&meta)
│
├── pass1_declare::run(&mut ctx, ast)
│   │
│   ├── for each decl in ast.declarations:
│   │   │
│   │   ├── DeclKind::Function(f)
│   │   │     └── functions::register(ctx, f, decl.span)
│   │   │         - check prelude shadow if !ctx.is_stdlib_module
│   │   │         - register_function(name, next_fn_id) — duplicate check
│   │   │
│   │   ├── DeclKind::Struct(s)
│   │   │     └── structs::register(ctx, s, decl.span)
│   │   │         - register_type(name, next_type_id)
│   │   │
│   │   ├── DeclKind::Class(c)
│   │   │     └── classes::register(ctx, c, decl.span)
│   │   │         - register_type(name, next_type_id)
│   │   │         - for each method: register_function(qualify(class, meth))
│   │   │         - for constructor: register_function(ctor_of(class))
│   │   │         - for destructor: register_function(dtor_of(class))
│   │   │         - record class_type_ids.insert(id)
│   │   │
│   │   ├── DeclKind::Interface(i) → interfaces::register(ctx, i)
│   │   ├── DeclKind::Enum(e)      → enums::register(ctx, e)
│   │   ├── DeclKind::TypeAlias(a) → aliases::register(ctx, a)
│   │   ├── DeclKind::ImplBlock(b) → impl_blocks::register(ctx, b)
│   │   ├── DeclKind::Variable(v)  → globals::register(ctx, v)     [phase 2]
│   │   ├── DeclKind::Import(i)    → (no id allocation)
│   │   └── DeclKind::ExportList(_) → (no id allocation)
│   │
│   └── verify_no_cycles_in_class_inheritance(ctx)
│
├── pass2_typecheck::run(&mut ctx, ast)
│   │
│   ├── for each top-level decl in ast.declarations:
│   │   │
│   │   ├── DeclKind::Function(f)
│   │   │   └── function::convert(ctx, f, decl.span) -> HirFunction
│   │   │        │
│   │   │        ├── ctx.scope.reset() ; ctx.current_locals.clear() ; ctx.reset_function_ids()
│   │   │        ├── params: lower_params(ctx, &f.params)
│   │   │        ├── return_type: resolve_type(ctx, &f.return_type, span)
│   │   │        ├── throws: lower_throws(ctx, &f.throws)
│   │   │        ├── body: block::convert(ctx, &f.body)
│   │   │        ├── locals: take(ctx.current_locals)
│   │   │        └── Build HirFunction via HirFunctionBuilder  [cf. §17.1]
│   │   │
│   │   ├── DeclKind::Struct(s)      → type_def::struct_def(ctx, s) -> HirTypeDef
│   │   ├── DeclKind::Class(c)
│   │   │   │
│   │   │   ├── type_def::class_def(ctx, c) -> HirTypeDef
│   │   │   │     - ctx.class_type_ids.insert(id)
│   │   │   │     - field_layouts[id] = captured layout
│   │   │   │     - method_tables[id] = { method_name → MethodEntry }
│   │   │   └── for each ClassMember:
│   │   │         ├── Method(m)      → function::convert_method(ctx, class_name, class_id, m, span)
│   │   │         │                    ├── self param: alloc ParamId, ctx.current_this = Some(id)
│   │   │         │                    ├── params utilisateurs
│   │   │         │                    └── body lowering avec ctx.current_class pinned
│   │   │         ├── Constructor(c) → function::convert_constructor(ctx, class_name, c, ctor.span)
│   │   │         │                    [span = ctor.span, PAS class_span — fix B14]
│   │   │         └── Destructor(d)  → function::convert_destructor(ctx, class_name, d, dtor.span)
│   │   │
│   │   ├── DeclKind::Interface(i)   → type_def::interface_def(ctx, i)
│   │   ├── DeclKind::Enum(e)        → type_def::enum_def(ctx, e)
│   │   ├── DeclKind::TypeAlias(a)   → type_def::alias_def(ctx, a)
│   │   └── DeclKind::ImplBlock(b)   → impl_block::convert(ctx, b)
│   │
│   └── (le dispatcher d'expressions/statements à l'intérieur de chaque body est décrit ci-dessous)
│
├── pass3_exceptions::run(&mut ctx)
│   │
│   ├── for each HirFunction f in ctx.program.functions:
│   │   └── throw_flow::compute(f) : Set<HirType>
│   │       │
│   │       └── visit body via ThrowCollector: HirVisitor
│   │             - HirStmtKind::Throw(e) → throws.insert(e.ty)
│   │             - HirStmtKind::TryCatch { try_block, catches }
│   │                   → subset = compute(try_block) - catches.types
│   │                   → throws.extend(subset)
│   │                   → for each catch: throws.extend(compute(catch.body))
│   │             - HirExprKind::Call { target, .. }
│   │                   → throws.extend(callee.throws)
│   │
│   ├── propagation::check(ctx, throw_sets)
│   │     - for each f: actual = throw_sets[f.id]; declared = f.throws
│   │     - for x in actual - declared:
│   │           ctx.err(SemanticError::UndeclaredException { func, exception, span })
│   │
│   └── catch_coverage::warn(ctx, throw_sets)
│         - for each TryCatch in program:
│             - computed try throws = throw_sets_of(try_block)
│             - for c in catches:
│                   if c.ty not in computed try throws:
│                       ctx.warn(UnreachableCatch { span: c.span })
│
└── if ctx.errors.empty() → Ok(ctx.program) else Err(ctx.errors)
```

### 13.1. Le dispatcher d'expression (pass2_typecheck/expr/mod.rs)

```
convert_expression(ctx, ast_expr) -> HirExpr
│
└── match ast_expr.kind {
      IntLiteral(v)             → literals::int_literal(ctx, v, span)
      FloatLiteral(v)           → literals::float_literal(ctx, v, span)
      BoolLiteral(b)            → literals::bool_literal(ctx, b, span)
      CharLiteral(c)            → literals::char_literal(ctx, c, span)
      StringLiteral(s)          → literals::string_literal(ctx, s, span)
      NullLiteral               → literals::null_literal(ctx, span)
      Identifier(name)          → identifier::check(ctx, name, span)
      This                      → this_expr::check(ctx, span)
      ScopedPath { ns, name }   → scoped_path::check(ctx, ns, name, span)

      Binary { left, op, right }
                                → dispatch_binary(ctx, left, op, right, span)
                                   └── classify ops by family:
                                       Add si string  → string_concat::concat_two
                                       Add si numeric → arith_binary::check(Add)
                                       Sub/Mul/Div/Mod → arith_binary::check
                                       Eq/NotEq       → cmp_binary::equality
                                       Less/LessEq/…  → cmp_binary::ordering
                                       And/Or         → logic_binary::check
                                       BitAnd/Or/Xor  → bit_binary::check
                                       ShiftLeft/Right → bit_binary::check
                                       Range/RangeIncl → range_binary::check

      Unary { op, operand }     → unary::check(ctx, op, operand, span)
      StringInterpolation(parts) → string_concat::from_interpolation(ctx, parts, span)

      FieldAccess { obj, field }     → field_access::check(ctx, obj, field, span)
      SafeFieldAccess { obj, field } → safe_field_access::check(ctx, obj, field, span)
      IndexAccess { obj, idx }       → index_access::check(ctx, obj, idx, span)

      FunctionCall { callee, args, ..} → function_call::check(ctx, callee, args, span)
      MethodCall { obj, method, args, ..} → method_call::check(ctx, obj, method, args, span)

      New { class_name, args, ..}    → new_expr::check(ctx, class_name, args, span)
      ArenaAllocate { class, args,..} → unreachable!("parser doesn't emit this")
      Malloc { target_type, count }  → malloc_expr::check(ctx, target_type, count, span)
      StructInit { name, fields }    → struct_init::check(ctx, name, fields, span)
      ArrayInit(elems)               → array_init::check(ctx, elems, span)
      TupleInit(elems)               → tuple_init::check(ctx, elems, span)

      AddressOf(inner)               → addr_of::check(ctx, inner, span)
      Dereference(inner)             → deref::check(ctx, inner, span)
      Spawn(inner)                   → spawn::check(ctx, inner, span)
      AsyncBlock(block)              → async_block::check(ctx, block, span)
      Await { future, timeout }      → await_expr::check(ctx, future, timeout, span)
      RefcountIncrement { object }   → unreachable!("only emitted by pass 6")
      RefcountDecrement { object }   → unreachable!("only emitted by pass 6")

      Block(b)                       → block_expr::check(ctx, b, span)
      Ternary { c, t, e }            → ternary::check(ctx, c, t, e, span)
      Match { value, arms }          → match_expr::check(ctx, value, arms, span)
      Lambda { params, body, is_async } → lambda::check(ctx, params, body, is_async, span)

      Assignment { target, value }   → assignment::assign(ctx, target, value, span)
      CompoundAssignment { target, op, value }
                                     → compound_assignment::check(ctx, target, op, value, span)
      PostIncrement(e)               → incdec::post_inc(ctx, e, span)
      PostDecrement(e)               → incdec::post_dec(ctx, e, span)
      PreIncrement(e)                → incdec::pre_inc(ctx, e, span)
      PreDecrement(e)                → incdec::pre_dec(ctx, e, span)

      Cast { expr, target_type }     → cast::check(ctx, expr, target_type, span)
      TypeCheck { expr, check_type } → type_check::check(ctx, expr, check_type, false, span)
      TypeCheckNot { expr, check_type } → type_check::check(ctx, expr, check_type, true, span)

      Error                          → error_propagator::propagate(ctx, span)
  }
```

Chaque thème est un fichier isolé, testable unitairement. Le match est **exhaustif**, pas de `_`, compilateur Rust force la mise à jour.

### 13.2. Le dispatcher de statement

Identique structure, 22 variantes listées dans §5.3 de l'audit SEMA_CODEGEN_REARCHITECTURE. Même principe.

---

<a id="14-arbre-codegen"></a>

## 14. Arbre d'appel complet — codegen

```
axle_codegen::compile(hir, &meta, target?)
│
├── Context::create() → LLVMContext
├── HirCodegen::new(&ctx, module_name)
├── cg.set_target(target)
│
├── Pass A — déclarer les fonctions runtime
│   ├── runtime_decl::arena::declare(cg)          [arena_allocate, arena_reset]
│   ├── runtime_decl::refcount::declare(cg)       [shared_alloc, refcount_inc/dec, shared_free]
│   ├── runtime_decl::exception::declare(cg)      [axle_throw]
│   └── runtime_decl::stdlib_ffi::declare(cg, meta)
│         └── for each module m in meta.modules:
│               for each fn in m.hir.functions where fn.is_native:
│                   cg.module.add_function(fn.ffi_symbol, signature_from(fn.params, fn.return_type), Some(Linkage::External))
│
├── Pass B — déclarer les types user
│   └── decl_types::declare_all(cg, hir)
│         for each (type_id, def) in hir.types:
│             match def:
│                 Struct { fields, .. } → cg.context.opaque_struct_type() + set_body
│                 Class { fields, .. }  → idem
│                 Enum / Interface / Alias → rien à faire côté LLVM
│
├── Pass C — déclarer les signatures de fonction
│   └── for each f in hir.functions:
│         functions::declare(cg, f)
│           - params_tys: map f.params to LLVM types
│           - ret_ty: map f.return_type
│           - linkage: External si f.is_native, sinon InternalLinkage
│           - cg.functions.push(FunctionValue)
│
├── Pass D — émettre les corps
│   └── for each (i, f) in hir.functions.iter().enumerate() where !f.is_native:
│         functions::emit_body(cg, i, f)
│           - entry bb, position builder
│           - bind_parameters(cg, f)   : alloca pour chaque param + store
│           - alloc_all_locals(cg, f)  : une alloca par HirLocal, pré-allouée
│           - cg.current_this = f.params.iter().find(|p| p.name == "self").map(|p| p.id)
│           - cg.current_function_ret = Some(f.return_type.clone())
│           - lower_block(cg, &f.body)
│           - if not terminated: emit_default_return(cg, &f.return_type)
│
├── Pass E — émettre les bodies de lambda
│   └── for each lambda in hir.lambdas:
│         lambda::emit_body(cg, lambda)
│
└── #[cfg(debug_assertions)] cg.module.verify()
```

### 14.1. Le dispatcher d'expression codegen

Déjà listé en §10.6. Chaque variante route vers un fichier dédié. Le payload (ex: `HirFieldExpr { receiver, index, origin }`) est passé entier — moins d'args inline dans le match.

### 14.2. Le dispatcher de statement codegen

```
lower_statement(cg, stmt) -> Result<(), CodegenError>
└── match &stmt.kind {
      HirStmtKind::Expression(e)     → { let _ = cg.lower_expr(e)?; Ok(()) }
      HirStmtKind::VariableDecl(v)   → var_decl::lower(cg, v)
      HirStmtKind::Return(opt)       → return_stmt::lower(cg, opt)
      HirStmtKind::Break             → control::br_to_loop_exit(cg)
      HirStmtKind::Continue          → control::br_to_loop_header(cg)
      HirStmtKind::Block(b)          → { for s in &b.stmts { lower_statement(cg, s)?; } Ok(()) }
      HirStmtKind::If(i)             → control::if_stmt(cg, i)
      HirStmtKind::While(w)          → control::while_stmt(cg, w)
      HirStmtKind::DoWhile(dw)       → control::do_while_stmt(cg, dw)
      HirStmtKind::ForLoop(fl)       → control::for_loop(cg, fl)
      HirStmtKind::ForOf(fo)         → iterators::for_of(cg, fo)
      HirStmtKind::ForIn(fi)         → iterators::for_in(cg, fi)
      HirStmtKind::Switch(sw)        → switch::lower(cg, sw)
      HirStmtKind::Throw(e)          → exceptions::throw(cg, e)
      HirStmtKind::TryCatch(tc)      → exceptions::try_catch(cg, tc)
      HirStmtKind::TryResources(tr)  → exceptions::try_resources(cg, tr)
      HirStmtKind::Synchronized(s)   → misc::synchronized(cg, s)
      HirStmtKind::Defer(d)          → misc::defer_push(cg, d)
      HirStmtKind::Free(e)           → misc::free(cg, e)
      HirStmtKind::SuperCall(args)   → misc::super_call(cg, args)
      HirStmtKind::Unset(n)          → misc::unset(cg, n)
  }
```

---

<a id="15-pipeline-memoire"></a>

## 15. Pipeline mémoire (Pass 6) — algorithme pas à pas

`axle_memory` consomme `HirProgram` sortant de sema, produit un `HirProgram` enrichi où chaque allocation a choisi sa stratégie (Stack/Arena/Heap/HeapShared) et où les inc/dec refcount sont insérés.

### 15.1. Les 7 sous-passes

```
axle_memory::analyze(hir) -> Result<HirProgram, Vec<MemoryError>>
│
├── 1. cfg::build_all(hir) → HashMap<FunctionId, ControlFlowGraph>
│
├── 2. liveness::compute(hir, cfgs) → HashMap<FunctionId, LivenessInfo>
│      - pour chaque HirLocal et ParamId : ensemble de basic-blocks où la var est « live »
│
├── 3. escape_analysis::analyze(hir, cfgs) → HashMap<HirNodeId, EscapeKind>
│      - EscapeKind { Local, ScopeExit, Returned, StoredInField, Shared }
│      - pour chaque HirExpr::HeapAlloc, détermine si le pointeur fuit
│
├── 4. storage_selection::select(hir, escapes, annotations) → HashMap<HirNodeId, Storage>
│      - Storage { Stack, Arena(arena_id), Heap, HeapShared }
│      - règles :
│          * fn a attribut @critical + EscapeKind::Local      → Stack
│          * EscapeKind::Returned + no-shared-in-ancestors   → Heap (caller owns)
│          * in request-scope arena + EscapeKind::Local       → Arena(request_arena_id)
│          * EscapeKind::StoredInField where field is shared<T>
│                                                             → HeapShared
│          * default                                          → Heap
│
├── 5. move_check::verify(hir, cfgs, liveness) → Vec<MoveError>
│      - walks CFG pour trouver les "use after move"
│      - remplace le vieux `move_analysis::count_in_expr` par une vraie analyse CFG
│
├── 6. refcount_insert::rewrite(hir, storage_decisions) → HirProgram
│      - pour chaque store/load d'une var `shared<T>`, insère RefcountInc/Dec aux bonnes positions
│      - pour chaque `let v = expr_shared` : insère `refcount_inc(v)` après
│      - pour chaque dernier use (computed par liveness) : insère `refcount_dec(v)`
│
└── 7. drop_insert::rewrite(hir, storage_decisions) → HirProgram
       - insère les appels dtor aux points de sortie appropriés
       - Stack : dtor à la sortie du block déclarant
       - Arena : pas de dtor individuel (arena_reset au scope exit)
       - Heap : dtor à la consumation (ownership transfer) ou au scope exit si retenu
       - HeapShared : dtor au passage de strong count → 0 (runtime)
```

### 15.2. Escape analysis — algorithme

```rust
// axle_memory/src/escape.rs (squelette)
#[derive(Clone, Copy, Debug)]
pub enum EscapeKind {
    Local,          // jamais passé au-delà du scope
    ScopeExit,      // passe à un block frère mais pas au-delà de la fonction
    Returned,       // valeur de retour
    StoredInField,  // stocké dans le champ d'un struct/class allocé ailleurs
    Shared,         // partagé entre threads ou stocké dans une collection shared
}

pub fn analyze(hir: &HirProgram, cfgs: &HashMap<FunctionId, Cfg>)
    -> HashMap<HirNodeId, EscapeKind>
{
    let mut out = HashMap::new();
    for f in &hir.functions {
        for local in &f.locals {
            let uses = collect_uses(&f.body, local.id);
            let escape = classify_escape(f, local, &uses);
            // for every alloc that wrote to local, record escape kind
            for alloc_site in find_alloc_sites_for_local(&f.body, local.id) {
                out.insert(alloc_site.node_id, escape);
            }
        }
    }
    out
}

fn classify_escape(f: &HirFunction, local: &HirLocal, uses: &[UseSite]) -> EscapeKind {
    if uses.iter().any(|u| u.is_return()) { return EscapeKind::Returned; }
    if uses.iter().any(|u| u.is_stored_in_field_shared()) { return EscapeKind::Shared; }
    if uses.iter().any(|u| u.is_stored_in_field()) { return EscapeKind::StoredInField; }
    if uses.iter().any(|u| u.is_passed_to_spawn()) { return EscapeKind::Shared; }
    EscapeKind::Local
}
```

### 15.3. Storage selection

```rust
pub fn select(
    hir: &HirProgram,
    escapes: &HashMap<HirNodeId, EscapeKind>,
    annotations: &FunctionAnnotations,
) -> HashMap<HirNodeId, Storage> {
    let mut out = HashMap::new();
    for f in &hir.functions {
        let is_critical = annotations.is_critical(f.id);
        let is_request = annotations.is_in_request_scope(f.id);  // marked @arena_scope or inferred
        let arena_id = annotations.request_arena_id(f.id);

        for node_id in walk_alloc_sites(f) {
            let escape = escapes.get(&node_id).copied().unwrap_or(EscapeKind::Heap);
            let storage = match (is_critical, is_request, escape) {
                (true, _, EscapeKind::Local) => Storage::Stack,
                (_, true, EscapeKind::Local) => Storage::Arena(arena_id),
                (_, true, EscapeKind::ScopeExit) => Storage::Arena(arena_id),
                (_, _, EscapeKind::Shared) => Storage::HeapShared,
                (_, _, _) => Storage::Heap,
            };
            out.insert(node_id, storage);
        }
    }
    out
}
```

### 15.4. Rewriting : HeapAlloc → StackAlloc / ArenaAlloc / HeapShared

```rust
pub fn rewrite_allocations(hir: &mut HirProgram, storages: &HashMap<HirNodeId, Storage>) {
    let mut rewriter = AllocationRewriter { storages };
    for f in &mut hir.functions {
        walk_hir_function_mut(&mut rewriter, f);
    }
}

struct AllocationRewriter<'a> { storages: &'a HashMap<HirNodeId, Storage> }
impl<'a> HirVisitorMut for AllocationRewriter<'a> {
    fn visit_expr_mut(&mut self, e: &mut HirExpr) {
        if let HirExprKind::HeapAlloc { ty, args } = &mut e.kind {
            match self.storages.get(&e.id) {
                Some(Storage::Stack)          => { e.kind = HirExprKind::StackAlloc { ty: *ty, args: std::mem::take(args) }; }
                Some(Storage::Arena(arena_id)) => { e.kind = HirExprKind::ArenaAlloc { ty: *ty, args: std::mem::take(args), arena: *arena_id }; }
                Some(Storage::HeapShared)     => { /* garder HeapAlloc mais flag shared = true OU nouvelle variante SharedAlloc */ }
                Some(Storage::Heap) | None    => { /* garder */ }
            }
        }
        walk_hir_expr_mut(self, e);
    }
}
```

### 15.5. Bilan

Après Pass 6 :
- **Arena fonctionne** : un HTTP handler marqué `@arena_scope` voit ses `new X()` devenir `ArenaAlloc`, codegen émet `axle_arena_allocate(size)`, runtime (§11.1) fournit l'impl bump allocator thread-local.
- **Stack alloc est optimal** : un objet non-escapant marqué `@critical` devient `StackAlloc`, codegen émet `alloca`.
- **Refcount fonctionne** : un `shared<User>` stocké dans une collection émet `axle_refcount_increment` après l'insert et `axle_refcount_decrement` à la sortie du scope.

---

# Partie IV — Polish du code

<a id="16-helpers"></a>

## 16. Helpers à extraire — catalogue complet

### 16.1. `ctx.mk_expr(span, ty, kind)` et `ctx.mk_stmt(span, kind)`

**Avant** — répété 60+ fois à travers `hir_builder/expr/*.rs` :
```rust
HirExpr::new(
    ctx.alloc_hir_node_id(),
    span,
    ty,
    HirExprKind::Foo { ... },
)
```

**Après** :
```rust
// impl SemaCtx
pub fn mk_expr(&mut self, span: Span, ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(self.alloc_hir_node_id(), span, ty, kind)
}
pub fn mk_stmt(&mut self, span: Span, kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, span)
}
pub fn mk_error(&mut self, span: Span, ty: HirType) -> HirExpr {
    HirExpr::error(self.alloc_hir_node_id(), span, ty)
}
```

**Usage** — avant/après sur `allocation::new_expr` :
```rust
// AVANT (25 lignes)
let ty_id = match ctx.types_by_name.get(class_name).copied() {
    Some(id) => id,
    None => {
        ctx.err(SemanticError::undefined_type(class_name, span));
        for a in args {
            let _ = convert_expression(ctx, a);
        }
        return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
    }
};
let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
HirExpr::new(
    ctx.alloc_hir_node_id(),
    span,
    HirType::HeapOwned(Box::new(HirType::User(ty_id))),
    HirExprKind::HeapAlloc { ty: ty_id, args: hir_args },
)

// APRÈS (10 lignes)
let ty_id = ctx.lookup_type_or_walk_args(class_name, args, span)?;
let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
ctx.mk_expr(
    span,
    HirType::HeapOwned(Box::new(HirType::User(ty_id))),
    HirExprKind::HeapAlloc { ty: ty_id, args: hir_args },
)
```

### 16.2. `ctx.lookup_type_or_err(name, span)` et variantes

**Avant** — répété 4+ fois dans `allocation.rs`, `struct_init`, `scoped_path` :
```rust
let ty_id = match ctx.types_by_name.get(name).copied() {
    Some(id) => id,
    None => {
        ctx.err(SemanticError::undefined_type(name, span));
        // walk children to accumulate errors
        for a in args { let _ = convert_expression(ctx, a); }
        return HirExpr::error(...);
    }
};
```

**Après** :
```rust
// impl SemaCtx
pub fn lookup_type_or_err(&mut self, name: &str, span: Span) -> Option<TypeId> {
    match self.types_by_name.get(name).copied() {
        Some(id) => Some(id),
        None => {
            self.err(SemanticError::undefined_type(name, span));
            None
        }
    }
}

// Pour le walk-children-to-accumulate-errors :
pub fn walk_exprs_for_errors(&mut self, args: &[AstExpression]) {
    for a in args {
        let _ = convert_expression(self, a);
    }
}
```

### 16.3. `cg.zero_of(ty)`

**Avant** — dupliqué partiellement dans `misc.rs`, `functions.rs`, `aggregates.rs` :
```rust
fn zero_of(ty: BasicTypeEnum) -> BasicValueEnum {
    match ty {
        BasicTypeEnum::IntType(it) => it.const_zero().into(),
        BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
        BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
        BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
        BasicTypeEnum::StructType(st) => st.const_zero().into(),
        BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
    }
}
```

**Après** — une méthode unique dans `emit/mod.rs` :
```rust
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
        match ty {
            BasicTypeEnum::IntType(it)    => it.const_zero().into(),
            BasicTypeEnum::FloatType(ft)  => ft.const_zero().into(),
            BasicTypeEnum::PointerType(pt)=> pt.const_null().into(),
            BasicTypeEnum::ArrayType(at)  => at.const_zero().into(),
            BasicTypeEnum::StructType(st) => st.const_zero().into(),
            BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
        }
    }
}
```

### 16.4. `cg.as_ptr_or_spill(value, label)`

**Avant** — dupliqué 4 fois (mem.rs, assignment.rs, aggregates.rs) :
```rust
let recv_ptr = match recv_val {
    BasicValueEnum::PointerValue(p) => p,
    other => {
        let ty = other.get_type();
        let tmp = cg.builder.build_alloca(ty, "recv.tmp").map_err(llvm_err)?;
        cg.builder.build_store(tmp, other).map_err(llvm_err)?;
        tmp
    }
};
```

**Après** :
```rust
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn as_ptr_or_spill(&mut self, v: BasicValueEnum<'ctx>, label: &str)
        -> Result<PointerValue<'ctx>, CodegenError>
    {
        match v {
            BasicValueEnum::PointerValue(p) => Ok(p),
            other => {
                let ty = other.get_type();
                let tmp = self.builder.build_alloca(ty, label)?;
                self.builder.build_store(tmp, other)?;
                Ok(tmp)
            }
        }
    }
}
```

Usage : `let recv_ptr = cg.as_ptr_or_spill(recv_val, cg.labels.recv_tmp())?;`

### 16.5. `impl From<BuilderError> for CodegenError`

**Avant** — `fn llvm_err` dupliquée dans 10 fichiers + usage `.map_err(llvm_err)` sur chaque appel builder.

**Après** :
```rust
// axle_codegen/src/error.rs
impl From<inkwell::builder::BuilderError> for CodegenError {
    fn from(e: inkwell::builder::BuilderError) -> Self {
        CodegenError::LlvmError { message: e.to_string() }
    }
}
```

Usage direct avec `?` : `let ptr = cg.builder.build_alloca(ty, label)?;` — plus besoin de `.map_err(llvm_err)`.

### 16.6. `cg.emit_memset_zero(ptr, size)`

Actuellement `alloc_zero_init` fait un `build_memset` inline. Si demain on l'appelle depuis arena_alloc, heap_alloc, shared_alloc séparément, chaque site le réécrit. Méthode :
```rust
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn emit_memset_zero(&mut self, ptr: PointerValue<'ctx>, size: u64)
        -> Result<(), CodegenError>
    {
        let size_v = self.context.i64_type().const_int(size, false);
        let i8_zero = self.context.i8_type().const_zero();
        self.builder.build_memset(ptr, 1, i8_zero, size_v)?;
        Ok(())
    }
}
```

### 16.7. `cg.emit_constructor_call(ty, ptr, args)`

Actuellement inliné 3× dans `mem.rs::alloc_and_construct` + `lower_heap_alloc` + (futur) arena/shared. Méthode :
```rust
impl<'ctx, 'meta> HirCodegen<'ctx, 'meta> {
    pub fn emit_constructor_call(&mut self, ty: TypeId, receiver: PointerValue<'ctx>, args: &[HirExpr])
        -> Result<(), CodegenError>
    {
        let ctor_fn_id = self.lookup_constructor(ty)
            .ok_or(CodegenError::NoConstructor { ty })?;
        let f = self.functions[ctor_fn_id.0 as usize];
        let mut llvm_args: Vec<BasicMetadataValueEnum<'ctx>> = vec![receiver.into()];
        for a in args {
            let v = self.lower_expr(a)?;
            llvm_args.push(v.into());
        }
        self.builder.build_call(f, &llvm_args, self.labels.ctor_call())?;
        Ok(())
    }
}
```

### 16.8. `HirVisitor` — déjà présent, à utiliser

Le trait existe déjà dans `axle_hir::visitor` (790 lignes de code). Il expose :
```rust
pub trait HirVisitor {
    fn visit_function(&mut self, f: &HirFunction) { walk_hir_function(self, f); }
    fn visit_block(&mut self, b: &HirBlock) { walk_hir_block(self, b); }
    fn visit_stmt(&mut self, s: &HirStmt) { walk_hir_stmt(self, s); }
    fn visit_expr(&mut self, e: &HirExpr) { walk_hir_expr(self, e); }
    fn visit_lvalue(&mut self, lv: &HirLValue) { walk_hir_lvalue(self, lv); }
}
```

Et leur version mut. **Toutes les passes de sema/memory doivent l'utiliser**. Exemple — `ThrowCollector` :

```rust
#[derive(Default)]
struct ThrowCollector { throws: HashSet<HirType> }
impl HirVisitor for ThrowCollector {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::Throw(e) = &s.kind {
            self.throws.insert(e.ty.clone());
        }
        walk_hir_stmt(self, s);
    }
}
```

**25 lignes** remplacent les 150+ lignes de `pass5_ownership::move_analysis::count_in_stmt` + `count_in_expr`. Et c'est **exhaustif par construction** — pas de `_ => {}`.

### 16.9. Le test helper

```rust
// axle_codegen/tests/common.rs (nouveau)
pub fn compile_verify(hir: &HirProgram) -> Module<'static> {
    let meta = StdlibMetadata::empty();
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

Usage : `compile_verify(&hir_with_one_fn(my_fn));` — 1 ligne, remplace 6 lignes par test.

---

<a id="17-builders"></a>

## 17. Builders à instancier

Principe : une fonction à 5+ arguments devient une **struct mutable** dont les setters sont des méthodes, puis un `build()` final.

### 17.1. `HirFunctionBuilder`

**Problème actuel** — `convert_method(ctx, class_name, class_type_id, decl, span)` et ses 3 cousines font toutes ça :

```rust
ctx.scope.reset();
ctx.current_locals.clear();
ctx.reset_function_ids();

let self_id = ctx.alloc_param_id();
let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_type_id)));
ctx.scope.declare(/* self */);
let self_param = HirParameter { ... };
let mut params = vec![self_param];
params.extend(decl.params.iter().map(|p| lower_param(ctx, p)));

let return_type = resolve_type(ctx, &decl.return_type, span);
let throws = decl.throws.iter().map(|t| resolve_type(ctx, t, span)).collect();

let prev_class = ctx.current_class.replace(class_type_id);
let body = block::convert(ctx, &decl.body);
ctx.current_class = prev_class;
let locals = std::mem::take(&mut ctx.current_locals);

HirFunction {
    id: FunctionId::new(0),
    name: format!("{}.{}", class_name, decl.name),
    params, return_type, body, throws,
    is_async: decl.is_async,
    is_native: decl.is_native,
    locals, span,
}
```

**~30 lignes × 3 variantes ≈ 90 lignes de répétition.**

**Après** :

```rust
// axle_sema/src/pass2_typecheck/builder.rs (nouveau)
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
    pub fn new(ctx: &'a mut SemaCtx<'meta>, span: Span) -> Self {
        ctx.scope.reset();
        ctx.current_locals.clear();
        ctx.reset_function_ids();
        Self {
            ctx,
            name: None,
            implicit_self: None,
            enclosing_class: None,
            params: Vec::new(),
            return_type: HirType::Unit,
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            span,
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self { self.name = Some(name.into()); self }

    /// Add an implicit `self` as Param(0), typed HeapOwned<User(class_id)>.
    /// Binds `ctx.current_this` to its ParamId so `this_expr` resolves it.
    pub fn with_self(mut self, class_id: TypeId) -> Self {
        let id = self.ctx.alloc_param_id();
        let ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
        self.ctx.scope.declare("self".into(), Symbol { kind: SymbolKind::Param(id), ty: ty.clone() });
        self.params.push(HirParameter {
            id, name: "self".into(), ty,
            ownership: OwnershipKind::Borrowed, span: self.span,
        });
        self.implicit_self = Some(class_id);
        self.ctx.current_this = Some(id);
        self
    }

    pub fn with_params(mut self, ast_params: &[Parameter]) -> Self {
        for p in ast_params {
            self.params.push(lower_param(self.ctx, p));
        }
        self
    }

    pub fn with_return(mut self, ast_ty: &AxleType) -> Self {
        self.return_type = resolve_type(self.ctx, ast_ty, self.span);
        self
    }

    pub fn with_throws(mut self, ast_throws: &[AxleType]) -> Self {
        self.throws = ast_throws.iter()
            .map(|t| resolve_type(self.ctx, t, self.span))
            .collect();
        self
    }

    pub fn is_async(mut self, b: bool) -> Self { self.is_async = b; self }
    pub fn is_native(mut self, b: bool) -> Self { self.is_native = b; self }

    /// Build under `enclosing_class = Some(class_id)` so `ctx.current_class`
    /// is pinned while the body walks.
    pub fn enclosing_class(mut self, class_id: TypeId) -> Self {
        self.enclosing_class = Some(class_id); self
    }

    /// Lower the body and consume the builder.
    pub fn build(self, body: &AstBlock) -> HirFunction {
        let prev_class = self.ctx.current_class;
        if let Some(c) = self.enclosing_class { self.ctx.current_class = Some(c); }
        let hir_body = block::convert(self.ctx, body);
        self.ctx.current_class = prev_class;
        self.ctx.current_this = None;
        let locals = std::mem::take(&mut self.ctx.current_locals);

        HirFunction {
            id: FunctionId::new(0),
            name: self.name.expect("builder: name required"),
            params: self.params,
            return_type: self.return_type,
            body: hir_body,
            throws: self.throws,
            is_async: self.is_async,
            is_native: self.is_native,
            locals,
            span: self.span,
        }
    }
}
```

**Usage** dans `pass2_typecheck/function.rs` — `convert_method` devient :
```rust
pub fn convert_method(ctx: &mut SemaCtx, class_name: &str, class_id: TypeId,
                     decl: &AstFunctionDecl, span: Span) -> HirFunction
{
    HirFunctionBuilder::new(ctx, span)
        .with_name(axle_hir::naming::qualify_llvm(class_name, &decl.name))
        .with_self(class_id)
        .with_params(&decl.params)
        .with_return(&decl.return_type)
        .with_throws(&decl.throws)
        .is_async(decl.is_async)
        .is_native(decl.is_native)
        .enclosing_class(class_id)
        .build(&decl.body)
}
```

**10 lignes vs 30.** Auto-documenté. Et surtout : `convert_constructor`, `convert_destructor`, `convert` (top-level fn) deviennent chacun ~10 lignes, réutilisant le même builder.

### 17.2. `HirCallBuilder` (codegen)

**Problème** — chaque site d'appel dans codegen reconstruit les args, résout le target, fait le build_call. ~15 lignes par type de call (`Function`, `Method`, `Builtin`, `Constructor`, `Lambda`, `Import`).

**Solution** :

```rust
// axle_codegen/src/emit/expr/call_builder.rs
pub struct HirCallBuilder<'cg, 'ctx, 'meta> {
    cg: &'cg mut HirCodegen<'ctx, 'meta>,
    target_fn: FunctionValue<'ctx>,
    prelude_args: Vec<BasicMetadataValueEnum<'ctx>>,    // receiver pour méthodes, sret pour out-param
    label: String,
}

impl<'cg, 'ctx, 'meta> HirCallBuilder<'cg, 'ctx, 'meta> {
    pub fn function(cg: &'cg mut HirCodegen<'ctx, 'meta>, id: FunctionId, label: String) -> Self {
        Self { target_fn: cg.functions[id.0 as usize], prelude_args: Vec::new(), cg, label }
    }
    pub fn method(cg: &'cg mut HirCodegen<'ctx, 'meta>, class: TypeId, meth: MethodId,
                  receiver: BasicValueEnum<'ctx>, label: String) -> Self
    {
        let fn_id = cg.method_fn_id(class, meth);
        let f = cg.functions[fn_id.0 as usize];
        Self { target_fn: f, prelude_args: vec![receiver.into()], cg, label }
    }
    pub fn builtin(cg: &'cg mut HirCodegen<'ctx, 'meta>, id: BuiltinId, label: String) -> ...
    // ...

    pub fn with_args(mut self, args: &[HirExpr]) -> Result<Self, CodegenError> {
        for a in args {
            let v = self.cg.lower_expr(a)?;
            self.prelude_args.push(v.into());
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

Usage :
```rust
// emit/expr/calls.rs
pub fn lower(cg, c: &HirCall, result_ty: &HirType) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &c.target {
        HirCallTarget::Function(id) => HirCallBuilder::function(cg, *id, "call".into()).with_args(&c.args)?.build(),
        HirCallTarget::Method { class, method } => {
            let recv = cg.lower_expr(&c.args[0])?;
            HirCallBuilder::method(cg, *class, *method, recv, "method.call".into())
                .with_args(&c.args[1..])?.build()
        }
        HirCallTarget::Builtin(id) => HirCallBuilder::builtin(cg, *id, "builtin.call".into()).with_args(&c.args)?.build(),
        // ...
    }
}
```

### 17.3. `HirAllocBuilder` (codegen)

Pour unifier `StackAlloc`, `ArenaAlloc`, `HeapAlloc`, `HeapSharedAlloc`, chacun avec ctor + memset + args lowering :

```rust
pub enum AllocKind { Stack, Arena(ArenaId), Heap, HeapShared }

pub struct HirAllocBuilder<'cg, 'ctx, 'meta> {
    cg: &'cg mut HirCodegen<'ctx, 'meta>,
    ty: TypeId,
    kind: AllocKind,
    args: Vec<HirExpr>,
    label: String,
}

impl<'cg, 'ctx, 'meta> HirAllocBuilder<'cg, 'ctx, 'meta> {
    pub fn new(cg, ty, kind, label) -> Self { ... }
    pub fn args(mut self, args: &[HirExpr]) -> Self { self.args = args.to_vec(); self }

    pub fn build(mut self) -> Result<PointerValue<'ctx>, CodegenError> {
        let size = self.cg.type_mapper.size_of(self.ty)?;
        let ptr = match self.kind {
            AllocKind::Stack => self.alloca(),
            AllocKind::Arena(_) => self.call_runtime(fn_name::ARENA_ALLOCATE, size),
            AllocKind::Heap => self.call_runtime(fn_name::MALLOC, size),
            AllocKind::HeapShared => self.call_runtime(fn_name::SHARED_ALLOC, size),
        }?;
        self.cg.emit_memset_zero(ptr, size)?;
        self.cg.emit_constructor_call(self.ty, ptr, &self.args)?;
        Ok(ptr)
    }

    fn alloca(&mut self) -> Result<PointerValue<'ctx>, _> { /* LLVM alloca */ }
    fn call_runtime(&mut self, axle_name: &str, size: u64) -> Result<PointerValue<'ctx>, _> {
        let sym = self.cg.abi.resolve_runtime(axle_name)?;
        let f = self.cg.module.get_function(sym).expect("runtime fn pre-declared");
        let size_v = self.cg.context.i64_type().const_int(size, false);
        let ptr = self.cg.builder.build_call(f, &[size_v.into()], &self.label)?
            .try_as_basic_value().left().unwrap().into_pointer_value();
        Ok(ptr)
    }
}
```

Usage dans `emit/expr/allocation.rs` :
```rust
pub fn heap(cg, a: &HirHeapAlloc) -> Result<..., _> {
    HirAllocBuilder::new(cg, a.ty, AllocKind::Heap, cg.labels.heap_alloc()).args(&a.args).build().map(Into::into)
}
pub fn arena(cg, a: &HirArenaAlloc) -> Result<..., _> {
    HirAllocBuilder::new(cg, a.ty, AllocKind::Arena(a.arena), cg.labels.arena_alloc()).args(&a.args).build().map(Into::into)
}
pub fn stack(cg, a: &HirStackAlloc) -> Result<..., _> {
    HirAllocBuilder::new(cg, a.ty, AllocKind::Stack, cg.labels.stack_alloc()).args(&a.args).build().map(Into::into)
}
```

### 17.4. `HirIfBuilder` / `HirLoopBuilder` (codegen)

Les lowerers `if_stmt`, `while_stmt`, `do_while`, `for_loop`, `for_of`, `for_in` font tous :
- entry BB, cond BB, body BB, exit BB
- push LoopContext
- gérer break/continue
- pop LoopContext

30-50 lignes chacun, avec beaucoup de duplication. Un `HirLoopBuilder { label, pre_action, cond, body, post_action }.build()` condenserait à ~10 lignes par site.

### 17.5. Pour sema : `ExprDispatcher`

Comme présenté §10.6 mais côté sema : le dispatcher d'expression devient une méthode `SemaCtx::convert_expression(&mut self, e: &AstExpression) -> HirExpr` au lieu d'une fonction libre, et chaque thème est une méthode. Ça permet :
- chaque thème accède à `self.*` sans le passer comme arg
- les tests unitaires construisent un `SemaCtx` une fois et appellent `.convert_expression(e)` directement
- signature à 1 argument (l'expression) pour toute la chaîne

---

<a id="18-constantes"></a>

## 18. Constantes et strings à centraliser

### 18.1. Module `axle_codegen::labels`

**Nouveau fichier** : `axle_codegen/src/labels.rs`. Centralise toutes les chaînes label LLVM utilisées dans le codegen. Ces chaînes apparaissent dans l'IR (`.ll`) comme noms de valeurs / blocs ; les garder cohérentes aide le debugging.

```rust
//! LLVM value and basic-block name labels used throughout codegen.
//!
//! All label strings live here. Keeping them centralised means :
//!   1. `grep` on `.ll` output is deterministic.
//!   2. Renaming a label is a one-line edit.
//!   3. Labels with runtime indices (match.arm0, for.body3) go through
//!      helper fns rather than `format!` scattered across the codebase.

// Allocations
pub const LL_HEAP_ALLOC: &str  = "heap.alloc";
pub const LL_STACK_ALLOC: &str = "stack.alloc";
pub const LL_ARENA_ALLOC: &str = "arena.alloc";
pub const LL_SHARED_ALLOC: &str = "shared.alloc";
pub const LL_CTOR_CALL: &str   = "ctor.call";
pub const LL_RECV_SPILL: &str  = "recv.tmp";

// Control flow
pub const LL_IF_THEN: &str    = "if.then";
pub const LL_IF_ELSE: &str    = "if.else";
pub const LL_IF_MERGE: &str   = "if.merge";
pub const LL_IFEXPR_THEN: &str = "ifx.then";
pub const LL_IFEXPR_ELSE: &str = "ifx.else";
pub const LL_IFEXPR_MERGE: &str = "ifx.merge";

pub const LL_WHILE_HEADER: &str = "while.header";
pub const LL_WHILE_BODY: &str   = "while.body";
pub const LL_WHILE_EXIT: &str   = "while.exit";
pub const LL_DO_BODY: &str      = "do.body";
pub const LL_DO_COND: &str      = "do.cond";
pub const LL_DO_EXIT: &str      = "do.exit";
pub const LL_FOR_HEADER: &str   = "for.header";
pub const LL_FOR_BODY: &str     = "for.body";
pub const LL_FOR_UPDATE: &str   = "for.update";
pub const LL_FOR_EXIT: &str     = "for.exit";

// Match
pub const LL_MATCH_MERGE: &str = "match.merge";
pub const LL_MATCH_SLOT: &str  = "match.slot";
pub const LL_MATCH_EQ: &str    = "match.eq";
pub const LL_MATCH_VAL: &str   = "match.val";
pub fn ll_match_arm(i: usize) -> String { format!("match.arm{}", i) }
pub fn ll_match_next(i: usize) -> String { format!("match.next{}", i) }

// I/O builtins
pub const LL_PRINT_SEXT: &str = "print.sext";
pub const LL_PRINT_FPEXT: &str = "print.fpext";
pub const LL_STR_CONCAT: &str = "str.concat";
pub const LL_CSTR: &str       = "cstr";
pub const LL_PRINTLN_NL: &str = "println.nl";
pub const LL_PRINT: &str      = "print";

// Free / throw
pub const LL_FREE_CALL: &str  = "free.call";
pub const LL_THROW_CALL: &str = "throw.call";

// Refcount
pub const LL_RC_INC: &str     = "rc.inc";
pub const LL_RC_DEC: &str     = "rc.dec";

// Spawn/await
pub const LL_SPAWN: &str      = "spawn";
pub const LL_AWAIT: &str      = "await";
```

Ou version OO — une `LabelFactory` instancée par `HirCodegen` avec counter interne :
```rust
pub struct LabelFactory {
    arm_counter: usize,
}
impl LabelFactory {
    pub fn match_arm(&mut self) -> String {
        let i = self.arm_counter; self.arm_counter += 1;
        format!("match.arm{}", i)
    }
}
```

### 18.2. Module `axle_hir::naming` — étendu

Aujourd'hui `naming.rs` a `ctor_of`, `dtor_of`, `qualify`, `strip_qualifier`. **À ajouter** :

```rust
/// Separator used in LLVM function names (class methods).
/// DIFFERENT from QUALIFIED_SEP which is used for HashMap keys.
pub const LLVM_SEP: &str = ".";

/// Return the LLVM-visible name of a class method.
/// Example: llvm_name("Counter", "inc") → "Counter.inc".
pub fn llvm_name(class: &str, member: &str) -> String {
    format!("{}{}{}", class, LLVM_SEP, member)
}

/// Prefix reserved for internal (`__`-prefixed) identifiers.
pub const INTERNAL_PREFIX: &str = "__";

pub fn is_internal(name: &str) -> bool { name.starts_with(INTERNAL_PREFIX) }
```

Et **supprimer** les `format!("{}::{}", class, method)` et `format!("{}.{}", class, method)` dans le code : toujours passer par `naming::qualify` (clé) ou `naming::llvm_name` (output).

### 18.3. Module `axle_common::abi` — déjà en bonne forme

Déjà bien structuré :
```rust
pub mod fn_name { pub const PRINT: &str = "print"; ... }
pub mod symbol { pub const PRINT: &str = "__axle_print"; ... }
pub mod mod_path { pub const IO: &str = "std/io"; ... }
pub mod stdlib_symbol { pub fn mangle(module, name) -> String { ... } }
```

**À ajouter** :
- les constantes runtime manquantes listées §11.5 (SHARED_ALLOC, REFCOUNT_INC, etc.)
- un audit : s'assurer que le `RUNTIME_FUNCTIONS` array couvre tous les symboles du runtime (cf. ffi.rs)
- un test qui parcourt `RUNTIME_FUNCTIONS` et vérifie qu'un `module.get_function(def.llvm_symbol)` existe après `runtime_decl::declare_runtime_functions` — garantit la complétude

### 18.4. `BuiltinId` / `InternalRole` — constantes typées

Les audits précédents proposaient :
```rust
pub enum Builtin { Print, Println, Exit, Sleep, Now }
impl Builtin {
    pub fn id(self) -> BuiltinId { ... }
    pub fn name(self) -> &'static str { ... }
}
```

À adopter, avec un test round-trip : pour chaque variante, `Builtin::from_id(variant.id()) == Some(variant)`.

### 18.5. Format specifiers printf centralisés

`hir_codegen/builtins.rs::format_for(ty)` dispatch sur `HirType` vers `"%d"`/`"%ld"`/`"%f"`/`"%c"`/`"%s"`. À factoriser :

```rust
// axle_codegen/src/runtime_decl/printf_formats.rs
pub const FMT_I8: &str = "%d";
pub const FMT_I16: &str = "%d";
pub const FMT_I32: &str = "%d";
pub const FMT_I64: &str = "%ld";
pub const FMT_F32: &str = "%f";
pub const FMT_F64: &str = "%f";
pub const FMT_BOOL: &str = "%d";
pub const FMT_CHAR: &str = "%c";
pub const FMT_STRING: &str = "%s";

pub fn format_for(ty: &HirType) -> Option<&'static str> {
    match ty {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => Some(FMT_I32),
        HirType::I64 => Some(FMT_I64),
        HirType::F32 | HirType::F64 => Some(FMT_F64),
        HirType::Char => Some(FMT_CHAR),
        HirType::String => Some(FMT_STRING),
        _ => None,
    }
}
```

Test dédié : pour chaque variante primitive, `format_for(ty)` ne retourne pas `None`. Évite les bugs silencieux.

---

<a id="19-match-patterns"></a>

## 19. Patterns de match à factoriser

### 19.1. Le pattern `if let Err(_) = cond { ctx.err(...); }` répété

Il revient partout en sema. Plutôt que :
```rust
if let Err(e) = some_check() {
    ctx.err(e);
    return HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
}
```

Helper :
```rust
impl SemaCtx<'_> {
    pub fn propagate_err_or<T>(&mut self, r: Result<T, SemanticError>, span: Span)
        -> Option<T>
    {
        match r {
            Ok(v) => Some(v),
            Err(e) => { self.err(e); None }
        }
    }
}
```

Usage : `let Some(v) = ctx.propagate_err_or(check(...), span) else { return ctx.mk_error(span, HirType::Unit); };`

### 19.2. Le pattern « walk pour accumuler les erreurs »

Helper `SemaCtx::walk_children_for_errors(&[AstExpression])` évoqué §16.2.

### 19.3. Pattern « Some or err + placeholder »

```rust
let ty_id = ctx.lookup_type_or_err(name, span)
    .unwrap_or_else(|| { /* walk children */; return_placeholder_typeid });
```

Devient :
```rust
let Some(ty_id) = ctx.lookup_type_or_err(name, span) else {
    ctx.walk_children_for_errors(args);
    return ctx.mk_error(span, HirType::Unit);
};
```

### 19.4. Les 6 walkers → 6 `HirVisitor`

Comme §16.8. Chaque walker hand-roll de pass5 devient un impl `HirVisitor` + un `walk_hir_*(self, node)` qui descend automatiquement. Pas de match exhaustif à maintenir par walker, pas de `_ => {}`, pas d'oubli de TryCatch/Synchronized/etc.

### 19.5. Match sur payload struct vs destructuration inline

**Actuel** (hir_codegen/expr.rs) :
```rust
HirExprKind::Field { receiver, index, origin } =>
    super::mem::field(cg, receiver, *index, *origin, &expr.ty),
```

**Cible** — regrouper le payload dans une struct et passer la struct entière :
```rust
// axle_hir/src/expr.rs
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
    pub origin: TypeId,
}
pub enum HirExprKind {
    Field(HirFieldExpr),
    // ...
}

// axle_codegen/src/emit/expr/mod.rs
HirExprKind::Field(f) => super::mem::lower_field(cg, f, &expr.ty),
```

**Gain** : la signature de `lower_field` passe de 5 args à 3, les tests n'ont plus à reconstruire la tripe `(receiver, index, origin)` à la main.

### 19.6. Le pattern « match peak + extract »

Dans `method_call::resolve_method` :
```rust
let base = ctx.program.types.iter().find_map(|(id, def)| {
    if *id == class {
        if let axle_hir::HirTypeDef::Class { base, .. } = def { return *base; }
    }
    None
})?;
```

4 niveaux d'imbrication. Helper :
```rust
impl HirProgram {
    pub fn class_base(&self, id: TypeId) -> Option<TypeId> {
        let (_, def) = self.types.get(id.0 as usize)?;
        if let HirTypeDef::Class { base, .. } = def { *base } else { None }
    }
}
```

Usage : `let base = ctx.program.class_base(class)?;`

---

# Partie V — Plan de migration

<a id="20-phasage"></a>

## 20. Phasage recommandé

13 phases, chacune tient dans un ou deux PRs. Chaque phase **préserve la verdure** (57 test suites) et ajoute sa propre batterie de tests.

```
Phase 0 — Préparation (1 jour)
  ├── Activer `wildcard_enum_match_arm = deny` sur tout le workspace
  ├── Snapshot CI : tous les tests en vert, captures de sortie .ll pour chaque sample
  └── Consolider `.claude/roadmap/` pour refléter l'état réel (supprimer le ✅ faux sur D-02)

Phase 1 — Fondations runtime (3 jours, bloque beaucoup)
  ├── Implémenter arena bump allocator (§11.1) dans axle_runtime/src/arena.rs
  ├── Implémenter refcount atomic (§11.2) dans axle_runtime/src/refcount.rs
  ├── Renommer axle_throw en __axle_throw partout (fn_name, symbol, ffi)
  ├── Ajouter SHARED_ALLOC, REFCOUNT_INC, REFCOUNT_DEC, ARENA_ALLOCATE, ARENA_RESET dans abi.rs
  ├── Ajouter RuntimeFnDef dans RUNTIME_FUNCTIONS pour ces symboles
  └── Tests : chaque symbole runtime est callable via FFI depuis un programme C de test

Phase 2 — HIR naming + labels (1 jour)
  ├── Ajouter axle_hir::naming::{llvm_name, INTERNAL_PREFIX, is_internal, LLVM_SEP}
  ├── Ajouter axle_codegen/src/labels.rs avec toutes les constantes LL_*
  ├── Remplacer tous les format!("{}::{}", ...) → naming::qualify
  ├── Remplacer tous les format!("{}.{}", ...) → naming::llvm_name
  └── Tests : naming roundtrip, labels tests

Phase 3 — Extraction des helpers codegen (2 jours)
  ├── impl From<BuilderError> for CodegenError + usage `?` partout
  ├── Méthode cg.zero_of() — supprimer duplications
  ├── Méthode cg.as_ptr_or_spill(v, label) — supprimer duplications
  ├── Méthode cg.emit_memset_zero(ptr, size)
  ├── Méthode cg.emit_constructor_call(ty, ptr, args)
  └── Tests : refactor pur, pas de diff fonctionnel

Phase 4 — AbiResolver + stdlib dynamique (2 jours)
  ├── Ajouter axle_codegen/src/abi_resolver.rs
  ├── HirCodegen reçoit `&StdlibMetadata` en plus du HIR
  ├── Ajouter InternalRole::{Throw, Free, ArenaAllocate, ArenaReset, SharedAllocate,
  │   SharedFree, RefcountInc, RefcountDec, FutureGet, IntToString, ...}
  ├── build.rs de axle_stdlib remplit internal_functions pour ces rôles
  ├── Refactorer misc.rs et builtins.rs pour appeler cg.abi.resolve_*
  └── Tests : stdlib_concat_routed_via_metadata (§12.6) + un test similaire par role

Phase 5 — 4 sentinelles restantes → diagnostics (1 jour)
  ├── access.rs:70 → emit E0022
  ├── lvalue.rs:55 → emit E0022
  ├── function.rs:189 → emit E0009
  ├── types.rs:105 → emit E0009
  ├── Ajouter HirProgram::validate_references en debug
  └── Tests : compile_fail samples pour chaque sentinel

Phase 6 — Propagation erreurs hir_builder (1 jour)
  ├── Retirer .ok() dans analyzer.rs:331-334, propager le Vec<SemanticError>
  ├── Mapper hir_builder::BuildError → SemanticError
  ├── Supprimer la route "TypedProgram without hir" — elle n'arrive plus
  └── Tests : injecter une erreur HIR-only, vérifier qu'elle remonte

Phase 7 — Builders instanciés (3 jours)
  ├── HirFunctionBuilder (sema) — refactor convert/convert_method/convert_constructor/convert_destructor
  ├── HirCallBuilder (codegen) — refactor lower_call variants
  ├── HirAllocBuilder (codegen) — refactor heap/arena/stack/shared
  ├── Payloads enum regroupés : HirFieldExpr, HirCallExpr, HirHeapAlloc, etc.
  ├── Dispatchers expr/stmt 1-ligne par arm (§10.6)
  └── Tests : preserve les snapshots IR

Phase 8 — Codegen alloc branches distinctes (2 jours)
  ├── Séparer heap_alloc : vraiment appeler malloc runtime
  ├── Séparer stack_alloc : vraiment alloca LLVM (déjà le cas)
  ├── Séparer arena_alloc : appeler axle_arena_allocate
  ├── Ajouter shared_alloc : appeler axle_shared_alloc
  ├── Refcount inc/dec : vrais appels runtime
  └── Tests : samples compile_pass — tous tournent correctement ; ajouter test qui crée un objet
      dans une fn et le retourne — doit être malloc (pas alloca)

Phase 9 — Placeholders codegen stricts (1 jour)
  ├── Spawn/Await/AsyncBlock/Lambda/TypeCheck : émettre CodegenError::Unsupported au lieu de null
  ├── Identifier les samples qui exercent ces features → les déplacer dans pending_features/
  ├── Ajouter tests compile_fail pour chaque feature non supportée
  └── OU câbler les impls minimales (Spawn runtime stub qui panic)

Phase 10 — Suppression des passes legacy (3 jours)
  ├── Vérifier : hir_builder produit tout ce que les legacy produisaient
  ├── Supprimer analyzer/pass2_typecheck/ legacy
  ├── Supprimer analyzer/pass2_resolution/
  ├── Supprimer analyzer/pass3_typeinfer.rs, pass3_typewalk.rs
  ├── Supprimer analyzer/synthesize_class_members.rs
  ├── Supprimer analyzer/symbol_table.rs
  ├── Déplacer hir_builder/* vers pass2_typecheck/ (renommage)
  ├── Supprimer le program.clone() dans analyzer.rs
  └── Tests : 57 suites restent vertes

Phase 11 — pass5_ownership → axle_memory sur HIR (4 jours)
  ├── Créer axle_memory/src/cfg/ — construction CFG sur HirFunction
  ├── Créer axle_memory/src/escape/ — escape analysis
  ├── Créer axle_memory/src/storage/ — storage selection
  ├── Créer axle_memory/src/rewrite/ — réécriture HeapAlloc → StackAlloc/ArenaAlloc
  ├── Créer axle_memory/src/refcount_insert/ — insertion RefcountInc/Dec
  ├── Supprimer axle_sema/analyzer/pass5_ownership/
  ├── Pipeline : analyze → memory → codegen
  └── Tests : nouveaux samples qui démontrent stack/arena/heap selon escape

Phase 12 — Pass 3 exceptions réel (2 jours)
  ├── Implémenter pass3_exceptions::throw_flow, propagation, catch_coverage (cf. §9.6)
  ├── Supprimer throw_ctx_stack dans l'analyzer
  ├── Supprimer le in_throw_context workaround des appels undefined
  └── Tests : samples compile_fail pour E0260 UnhandledException

Phase 13 — Cleanup (2 jours)
  ├── Supprimer ir/* (CallGraph/FieldResolution/OwnershipMap obsolètes)
  ├── Supprimer TypedProgram, simplifier la surface Compiler
  ├── Compiler::compile(hir, &meta, target) — signature finale
  ├── Supprimer toute référence à axle_sema côté codegen
  └── Documentation mise à jour : roadmap reflète l'état terminal
```

**Total estimé** : ~27 jours de travail séquentiel pour un seul développeur. Parallélisable Phase 1 / Phase 2-3 / Phase 4.

---

<a id="21-tests"></a>

## 21. Préservation des tests — cartographie

### 21.1. Inventaire des tests à préserver absolument

| Suite | Count | Emplacement | Criticité |
|-------|-------|-------------|-----------|
| `axle_common` | 2 | unit | basse |
| `axle_ast` | intégration + complet | `tests/` | moyenne |
| `axle_parser` | intégration + unit | `tests/` | moyenne |
| `axle_sema` (hir_builder + analyzer) | ~130 | unit | **HAUTE** — régression = build cassé |
| `axle_memory` | unit + cfg | `tests/` | **HAUTE** quand porté sur HIR |
| `axle_codegen` (hir_codegen) | ~50 | unit | **HAUTE** — regression = binaire cassé |
| `axle_stdlib` (unit + marshal + system + handles + ffi_symbols + codegen_probe) | 26 | unit | **HAUTE** — stdlib = SSOT |
| `axle_stdlib_macros` | 2 | unit | basse |
| `axle_hir` | 6 | unit | basse |
| `axle_cli` (intégration) | 5+ | `tests/` | **HAUTE** — end-to-end |
| **Total** | **57 suites** | | |

### 21.2. Mapping phases → impact tests

| Phase | Tests impactés | Stratégie |
|-------|----------------|-----------|
| 0 (préparation) | Aucun | Seulement CI + snapshots |
| 1 (runtime arena/rc) | Aucun — runtime standalone | Ajouter tests unitaires pour l'arena |
| 2 (naming+labels) | Aucun (substitution textuelle) | OK |
| 3 (helpers codegen) | Aucun (refactor pur) | OK |
| 4 (AbiResolver) | hir_codegen (quelques ajustements) | Mise à jour snapshots IR si nom symbole change |
| 5 (sentinelles) | Ajoute 4 tests compile_fail | — |
| 6 (propagation erreurs) | Aucun — changement interne | OK |
| 7 (builders) | hir_builder + hir_codegen | Refactor, doit rester vert |
| 8 (alloc branches) | hir_codegen | IR snapshots changent (alloca → call @malloc) — **à valider manuellement** |
| 9 (placeholders stricts) | Certains tests Spawn/Await | Les déplacer vers `pending_features/` et ajouter tests d'erreur |
| 10 (suppression legacy) | analyzer tests (~50) | Migrer vers hir_builder tests équivalents |
| 11 (memory sur HIR) | pass5_ownership tests | Porter vers `axle_memory` sur HIR |
| 12 (exceptions) | Nouveaux tests, pas de destruction | — |
| 13 (cleanup) | Ajustement surface `Compiler` | Tests e2e `axle_cli` à adapter |

### 21.3. Samples `.axle` à surveiller

Les 40+ samples dans `tests/samples/compile_pass/` **doivent tous rester verts** après chaque phase. Liste critique :

- `hello.axle` — le plus simple, si ça casse tout est cassé
- `ownership/new.axle` — test d'allocation objet (changera de comportement en Phase 8 : l'alloca devient malloc)
- `07_advanced/memory.axle` — malloc/free explicite, ne devrait pas être affecté
- `compile_fail/*` — chacun doit continuer à échouer avec le même code d'erreur
- `oop/*` — les méthodes, héritage, ctors
- `08_modules/*` — les imports, le seul gros test de résolution stdlib

### 21.4. Test IR snapshot (nouveau)

Ajouter un test e2e :
```rust
#[test]
fn hello_world_emits_expected_ir() {
    let src = include_str!("../samples/compile_pass/hello.axle");
    let ir = compile_to_ir_string(src).unwrap();
    // Assertions sur la forme :
    assert!(ir.contains("@main"));
    assert!(ir.contains("__axle_stdlib_io_println"));  // ou le symbole dynamique routé
    assert!(!ir.contains("undef"));   // pas de valeurs uninit
    assert!(!ir.contains("poison"));
}
```

Pareil pour chaque sample représentatif — 5 à 10 assertions. Ne fige pas l'IR entier (trop fragile), fige les invariants.

### 21.5. Tests de dynamisme stdlib (nouveaux)

Cf §12.6 — un test qui prouve que `StringConcat` est routé via `InternalRole` et pas via hardcode.

```rust
#[test]
fn internal_role_spawn_task_honoured() { ... }

#[test]
fn internal_role_string_concat_honoured() { ... }

#[test]
fn unknown_internal_role_fails_gracefully() {
    let meta = StdlibMetadata::empty();
    let hir = build_hir_with_string_concat();
    let err = axle_codegen::compile(&hir, &meta, None).unwrap_err();
    assert!(matches!(err[0], CodegenError::MissingInternal { role: InternalRole::StringConcat }));
}
```

---

<a id="22-checklist"></a>

## 22. Checklist finale

À cocher phase par phase.

### 22.1. Runtime

- [ ] `axle_arena_allocate` implémenté comme thread-local bump allocator avec freelist de chunks
- [ ] `axle_arena_reset` reset les chunks en les renvoyant dans la freelist (pas unmap)
- [ ] Les objets > CHUNK_SIZE fallback vers malloc standard, trackés pour arena_reset
- [ ] `axle_shared_alloc(size)` alloue `HEADER_SIZE + size`, initialise strong=1, retourne user_ptr
- [ ] `axle_refcount_increment` fetch_add atomique
- [ ] `axle_refcount_decrement` fetch_sub atomique, retourne 1 si strong devenait 0
- [ ] `axle_shared_free` libère le backing
- [ ] `__axle_throw` nommé de façon cohérente partout (supprime l'incohérence `axle_throw` vs `__axle_throw`)
- [ ] `__axle_spawn` soit retiré soit implémenté avec un thread pool minimal
- [ ] Tests FFI : un programme C qui link contre `axle_runtime` peut appeler chaque symbole

### 22.2. HIR

- [ ] `HirType` garde `HeapOwned / HeapShared / Borrow / ArenaRef` comme variantes distinctes
- [ ] `HirExprKind` a `StackAlloc / ArenaAlloc / HeapAlloc / SharedAlloc` comme variantes distinctes (ajouter Shared)
- [ ] `HirProgram::validate_references()` existe et est appelé en debug
- [ ] `HirProgram::class_base(id)`, `HirProgram::method_fn_id(class, meth)` helpers
- [ ] `axle_hir::naming` a `llvm_name`, `qualify`, `ctor_of`, `dtor_of`, `INTERNAL_PREFIX`, `is_internal`
- [ ] `InternalRole` étendu avec tous les rôles (§12.2)

### 22.3. Sema

- [ ] `analyze(ast, &meta) -> Result<HirProgram, Vec<SemanticError>>` — plus de TypedProgram
- [ ] Pas de `program.clone()`
- [ ] Passes legacy supprimées (pass2_typecheck/, pass2_resolution/, pass3_typeinfer, pass3_typewalk)
- [ ] hir_builder renommé en `pass2_typecheck/`
- [ ] `pass3_exceptions/` réel, pas stub
- [ ] `pass5_ownership/` supprimé (déplacé dans axle_memory)
- [ ] Toutes les sentinelles `TypeId::new(0)` ont un `ctx.err(...)` associé ou un `.expect()` justifié
- [ ] Erreurs hir_builder propagées à `analyze()` (plus de `.ok()`)
- [ ] `SemaCtx` a `current_this: Option<ParamId>`, plus de `Param(0)` hardcodé
- [ ] `HirFunctionBuilder` utilisé pour `convert`, `convert_method`, `convert_constructor`, `convert_destructor`
- [ ] `SemaCtx::mk_expr`, `mk_stmt`, `mk_error`, `lookup_type_or_err` centralisés
- [ ] `NamingCache::register_function` détecte les doublons et emit une erreur
- [ ] `HirVisitor` utilisé partout où un walk d'AST/HIR est nécessaire (plus de walkers hand-roll)

### 22.4. Codegen

- [ ] `compile(hir, &meta, target) -> Result<Module, Vec<CodegenError>>` — une seule API
- [ ] Plus de dépendance vers `axle_sema`, uniquement `axle_hir` + `axle_common`
- [ ] `AbiResolver` utilisé pour tous les symboles runtime et stdlib
- [ ] Zéro chaîne `"std/..."` ou `"__axle_..."` en dur dans hir_codegen (hors `axle_common::abi` et `InternalRole`)
- [ ] `heap_alloc`/`stack_alloc`/`arena_alloc` ont 3 implémentations LLVM distinctes
- [ ] `shared_alloc` ajouté
- [ ] `RefcountInc/Dec` émettent de vrais appels `axle_refcount_increment/decrement`
- [ ] Spawn/Await/Lambda/AsyncBlock/TypeCheck soit implémentés, soit émettent `CodegenError::Unsupported`
- [ ] Plus de placeholder silencieux (retourner null sans erreur)
- [ ] `HirCallBuilder`, `HirAllocBuilder`, `HirFunctionBuilder` utilisés
- [ ] Dispatcher d'expressions : 1 ligne par variante grâce aux payloads regroupés
- [ ] `labels` module créé, toutes les chaînes LL_* centralisées
- [ ] `impl From<BuilderError> for CodegenError` en place, `?` partout
- [ ] `cg.zero_of`, `cg.as_ptr_or_spill`, `cg.emit_memset_zero`, `cg.emit_constructor_call` en place
- [ ] `this_expr` utilise `cg.current_this` et non `Param(0)` hardcodé
- [ ] Pas de duplication de `method_tables` côté codegen (lit depuis `hir.types`)

### 22.5. Stdlib

- [ ] `build.rs` de `axle_stdlib` utilise `axle_parser` au lieu de regex pour extraire les fonctions
- [ ] `StdlibMetadata.internal_functions` rempli avec tous les rôles
- [ ] Tests : compile stdlib, vérifier que `stdlib_meta.bin` contient bien les rôles attendus
- [ ] `axle_stdlib::STDLIB_METADATA` reste la source de vérité
- [ ] Plus de fallback silencieux vers `axle_sema::analyze()` (sans stdlib) dans la CLI

### 22.6. Tests

- [ ] 57 suites vertes à chaque phase (snapshot pris Phase 0)
- [ ] Samples compile_pass tous verts à chaque phase
- [ ] Samples compile_fail tous rouges (avec le bon code d'erreur) à chaque phase
- [ ] Nouveaux tests : arena allocation réelle vs stack alloca (Phase 8)
- [ ] Nouveaux tests : dynamisme stdlib (Phase 4)
- [ ] Nouveaux tests : 4 sentinelles produisent les bons codes E00XX (Phase 5)
- [ ] Nouveaux tests : erreurs hir_builder remontent (Phase 6)
- [ ] Nouveaux tests : escape analysis décide Stack vs Arena vs Heap (Phase 11)
- [ ] Nouveaux tests : exceptions propagées ou erreur UnhandledException (Phase 12)

### 22.7. Qualité

- [ ] `wildcard_enum_match_arm = deny` sur tous les crates
- [ ] Plus de `_ => {}` dans les matches exhaustifs d'AST/HIR
- [ ] Aucune fonction avec 5+ arguments (soit builder, soit struct payload)
- [ ] Chaque fichier `pass2_typecheck/expr/*.rs` < 150 lignes
- [ ] Chaque fichier `hir_codegen/expr/*.rs` < 150 lignes
- [ ] Fichiers > 500 lignes audités : soit déjà justifiés (dispatcher), soit découpés
- [ ] Plus de `MVP` dans le code qui ne soit pas tracé dans la roadmap
- [ ] Commentaires disant « will be done » supprimés ou rattachés à un TODO numéroté

### 22.8. Documentation

- [ ] `.claude/roadmap/README.md` reflète l'état terminal (pas les affirmations fausses d'hier)
- [ ] Chaque crate a un README qui décrit son rôle, ses dépendances, ce qu'il consomme/produit
- [ ] `axle_runtime/README.md` documente le contract arena / refcount avec un schéma
- [ ] `axle_hir/README.md` documente que le HIR est le contrat sema↔memory↔codegen
- [ ] Un `ARCHITECTURE.md` à la racine qui remplace les 3 audits V1/V2/V3 par leur synthèse

---

---

# Partie VI — LSP-readiness (CONSOLIDATION V3.1)

<a id="23-lsp-synthese"></a>

## 23. Synthèse — 9 chantiers LSP-prep

La V3 initiale pose les fondations (HIR robuste, erreurs propagées, spans propres) mais laisse 9 chantiers non traités qui sont **nécessaires** à l'intégration d'un LSP et **beaucoup moins coûteux à faire pendant V3** qu'après.

| # | Chantier | Crate affecté | Coût | Bloque quoi si non fait ? |
|---|----------|---------------|------|----------------------------|
| **L-01** | Error recovery parser (retourne toujours un AST, avec nœuds `Error` localisés) | `axle_parser` | 1-2 sem | Le LSP ne fonctionne **pas du tout** sur du code en cours de frappe |
| **L-02** | Tolérance `HirExprKind::Error` dans toutes les passes (sema/memory/codegen) | `axle_sema`, `axle_memory`, `axle_codegen` | 3-5 jours | Une seule erreur syntaxique → aucune donnée HIR exploitable pour hover/completion |
| **L-03** | `SpanIndex` construit après chaque `build_hir` : `(SourceId, offset) → HirNodeRef` | `axle_hir` + `axle_sema` | 3-4 jours | Pas de hover, pas de goto-definition |
| **L-04** | `SymbolIndex` par scope : completion candidate list | `axle_sema` | 4-5 jours | Pas de completion |
| **L-05** | Reference index : `DefinitionSite → [UsageSpan]` | `axle_sema` | 3-4 jours | Pas de find-references, pas de rename |
| **L-06** | API salsa-ready : queries pures, pas de state caché, `Arc` partout | `axle_sema`, `axle_hir` | 1 sem | LSP bloqué sur un modèle batch lent |
| **L-07** | Gestion du code "unsaved" : `SourceMap` mutable en mémoire, découplage disque/éditeur | `axle_common` | 2 jours | LSP affiche les diagnostics du fichier disque, pas de l'éditeur |
| **L-08** | Text sync via Rope : appliquer les deltas éditeur efficacement | `axle_common` (ou nouveau `axle_text`) | 2-3 jours | LSP recompile le fichier entier à chaque frappe |
| **L-09** | Cancellation-awareness : `analyze` peut être interrompue | `axle_sema` | 2-3 jours | Une édition rapide enchaîne les compilations fantômes |

**Total : 4-6 semaines de travail supplémentaire**, intégrable dans les phases de l'audit V3 (pas une phase à part).

### 23.1. Principe général

Tout ce qui suit respecte **le principe d'immutabilité du HIR**. On ne demande jamais au compilateur de "mettre à jour partiellement" son output. On redonne à chaque fois un `HirProgram` complet, mais :
- la construction devient **tolérante aux trous** (L-01, L-02)
- la construction devient **observable** via des indexes (L-03, L-04, L-05)
- la construction devient **cacheable** par un framework externe (L-06, L-08, L-09)
- les inputs deviennent **addressables** par `(file, version)` (L-07)

L'idée centrale : `axle_sema::analyze` reste la fonction pure qu'elle était. Tout le travail LSP-spécifique vit dans `axle_lsp` qui **orchestre** autour de cette fonction pure via salsa. V3.1 prépare l'orchestration.

### 23.2. Ordre recommandé d'intégration

Ces chantiers ne sont pas tous indépendants :

```
L-07 (unsaved code)  ─┐
L-08 (text sync)     ─┤
L-01 (parser rec.)   ─┼──► L-02 (tolerance Error)
                      │        │
                      │        ├──► L-03 (SpanIndex)
                      │        │       │
                      │        │       ├──► L-04 (SymbolIndex)
                      │        │       │
                      │        │       └──► L-05 (Reference index)
                      │        │
                      │        └──► L-06 (salsa-ready)
                      │                │
                      └────────────────┴──► L-09 (cancellation)
```

**Ordre recommandé** : L-01 → L-02 → L-07 → L-08 → L-03 → L-04 → L-05 → L-06 → L-09.

### 23.3. Intégration dans le phasage V3

| Phase V3 | Additions V3.1 |
|----------|-----------------|
| Phase 0 — Préparation | ajouter les tests de regression LSP vides (vides pour l'instant) |
| Phase 1 — Runtime | inchangé |
| Phase 2 — Naming + labels | inchangé |
| Phase 3 — Helpers codegen | inchangé |
| Phase 4 — AbiResolver + stdlib dynamique | inchangé |
| Phase 5 — 4 sentinelles | ajouter une sentinelle supplémentaire : `HirStmtKind::Error` ajouté |
| Phase 6 — Propagation erreurs | passer de `Result` à `AnalysisOutput`. Le parser switchera juste après |
| Phase 6.5 — **Parser error recovery** (L-01) | NEW — 1-2 semaines |
| Phase 7 — Builders | ajouter les `HirNodeRef`, `SpanIndex` en parallèle |
| Phase 7.5 — **Indexes** (L-03, L-04, L-05) | NEW — 1 semaine |
| Phase 8 — Codegen alloc | inchangé |
| Phase 9 — Placeholders stricts | ajouter la tolérance `HirExprKind::Error` (L-02) |
| Phase 10 — Suppression legacy | inchangé |
| Phase 11 — Memory sur HIR | inchangé |
| Phase 12 — Exceptions | inchangé |
| Phase 12.5 — **Salsa + cancel + text sync** (L-06, L-08, L-09, L-07) | NEW — 1 semaine |
| Phase 13 — Cleanup | étendu : un README-LSP.md à la racine |

Total V3.1 : **13 phases + 3 sous-phases**, ~34 jours au lieu de 27.

---

<a id="24-error-recovery"></a>

## 24. Error recovery du parser

### 24.1. Le problème

L'utilisateur tape dans son éditeur :
```axle
fn main() {
    let user = us
}
```
Le parser actuel (`axle_parser`) détecte que `us` n'est pas suivi d'un `;` ni d'une suite d'expression valide et **retourne `Err(ParseError)`**. Le LSP n'a **rien** — pas d'AST, donc pas de HIR, donc pas de hover, pas de completion.

C'est **le** problème bloquant numéro 1 pour tout LSP.

### 24.2. Le principe d'error recovery

Le parser doit **toujours** retourner un `AstProgram`, quoi qu'il arrive. Les endroits où la grammaire ne tient pas produisent des nœuds **`Error`** dans l'AST, avec un `Span` précis, et l'erreur est ajoutée à un accumulateur `Vec<ParseError>`.

Signature cible :
```rust
// axle_parser/src/lib.rs
pub struct ParseResult {
    pub program: AstProgram,           // toujours construit
    pub errors: Vec<ParseError>,       // peut être non-vide
}

pub fn parse(source_id: SourceId, text: &str) -> ParseResult;
```

**Plus de `Result<Program, Error>`** en surface. Le LSP appelle `parse()`, reçoit un programme — peut-être troué — et continue le pipeline.

### 24.3. Variantes `Error` à ajouter à l'AST

L'AST a déjà `ExpressionKind::Error` et `StatementKind` pourrait en avoir un. Vérifier et compléter :

```rust
// axle_ast/src/expression.rs
pub enum ExpressionKind {
    // ...existants...
    /// Parser a rencontré un trou. Les sous-arbres partiels sont préservés
    /// quand c'est possible (par exemple, `foo.` avec rien après : on garde
    /// le receiver `foo`).
    Error {
        reason: ParseErrorKind,
        /// Sous-arbres parsés jusqu'au point de bug.
        partial: Vec<Expression>,
    },
}

// axle_ast/src/statement.rs
pub enum StatementKind {
    // ...existants...
    Error {
        reason: ParseErrorKind,
    },
}

// axle_ast/src/declaration.rs
pub enum DeclarationKind {
    // ...existants...
    Error {
        reason: ParseErrorKind,
    },
}
```

`ParseErrorKind` énumère les patterns (pas juste un string) :
```rust
pub enum ParseErrorKind {
    UnexpectedToken { expected: Vec<TokenKind>, got: TokenKind },
    UnclosedDelimiter { opening: char, at: Span },
    MissingFieldName,
    MissingFunctionBody,
    MissingExpressionAfter { prefix: String },
    InvalidFieldAccess,   // `foo.` sans nom
    // ...
}
```

### 24.4. Points de recovery

Le parser doit identifier des **synchronization points** où il peut reprendre proprement :

| Point | Comment synchroniser |
|-------|----------------------|
| `;` | Terminateur de statement. Si on est perdu dans un stmt, skip jusqu'au prochain `;`. |
| `}` | Fin de block. Si on est perdu, skip jusqu'au prochain `}` balancé. |
| `fn`, `class`, `struct`, `interface`, `enum`, `import` | Début de déclaration top-level. Si perdu au niveau top, skip jusqu'à un de ces keywords. |
| `)` | Fin de liste d'arguments. |
| `,` | Séparateur d'élément dans une liste. |

**Algorithme type (panic mode recovery)** :
```rust
fn parse_statement(&mut self) -> Statement {
    match self.try_parse_statement_kinds() {
        Ok(stmt) => stmt,
        Err(e) => {
            self.errors.push(e.clone());
            // Skip jusqu'au prochain ; ou }
            let start = self.current_span().start;
            while !self.is_eof() && !self.is_at(TokenKind::Semicolon) && !self.is_at(TokenKind::RBrace) {
                self.advance();
            }
            if self.is_at(TokenKind::Semicolon) { self.advance(); }
            let end = self.current_span().start;
            Statement::new(
                StatementKind::Error { reason: e.kind.clone() },
                Span { source: self.source_id, start: ByteOffset(start), end: ByteOffset(end) },
                self.alloc_node_id(),
            )
        }
    }
}
```

### 24.5. Recovery fin pour completion

Cas spécial critique : `foo.` (l'utilisateur tape un point, prêt à taper un nom de méthode). Le parser doit produire :
```rust
ExpressionKind::FieldAccess {
    object: Box::new(foo_expr),  // correctement parsé
    field: String::new(),        // nom vide = flag "completion trigger"
}
```

Pas un `Error`. Le LSP détecte `field == ""` → déclenche une completion sur les méthodes/fields du type de `foo`.

Pareil pour `foo(` : produire un `FunctionCall` avec `args: vec![]` + un flag "incomplete" → le LSP montre la signature de `foo`.

**Convention** : un `Expression.kind` ne contient jamais de `"trigger_completion: bool"` explicite. Le LSP détecte les patterns visuellement (field vide, liste d'args vide avec `(` trailing, etc.).

### 24.6. Impact sur les tests existants

- Les tests `compile_fail/*.axle` qui vérifiaient que le parser **retourne une erreur** doivent maintenant vérifier que `parse().errors` contient la bonne erreur, et que `parse().program` est bien construit (potentiellement troué).
- Les tests `compile_pass/*.axle` doivent vérifier que `parse().errors.is_empty()`.

Adapter les harnesses de test, pas les samples.

### 24.7. Tests nouveaux requis

```rust
#[test]
fn recovery_preserves_following_stmts() {
    let src = "fn f() { let x = us\nlet y = 42; }";
    let result = parse(SourceId(0), src);
    assert_eq!(result.errors.len(), 1);
    // Le `let y = 42;` doit être parsé normalement malgré l'erreur
    // au let précédent
    let fn_decl = &result.program.declarations[0];
    let body = extract_fn_body(fn_decl);
    assert_eq!(body.statements.len(), 2);
    assert!(matches!(body.statements[1].kind, StatementKind::VariableDecl(_)));
}

#[test]
fn trailing_dot_produces_empty_field_access() {
    let src = "fn f() { foo. }";
    let result = parse(SourceId(0), src);
    let fn_decl = &result.program.declarations[0];
    let stmt = &extract_fn_body(fn_decl).statements[0];
    // Devrait être FieldAccess { object: foo, field: "" }
    // pas une Error opaque
}

#[test]
fn unclosed_block_doesnt_eat_next_decl() {
    let src = "fn f() { let x = 1;\n\nfn g() : void {}";
    let result = parse(SourceId(0), src);
    assert!(result.errors.iter().any(|e| matches!(e.kind, ParseErrorKind::UnclosedDelimiter { .. })));
    // g() doit quand même être dans le programme
    assert_eq!(result.program.declarations.len(), 2);
}
```

### 24.8. Coût

**1-2 semaines** pour un parser récursif descent classique. Les principaux efforts :
- Identifier les sync points dans chaque méthode de parse
- Gérer les imbrications (si on skip jusqu'au `}`, compter les `{` traversés)
- Ajouter `Error` variants à l'AST et les propager sans exploser
- Adapter les tests existants
- Un test par type de recovery (stmt, expr, decl, field access)

---

<a id="25-tolerance-error"></a>

## 25. Tolérance aux nœuds `Error` dans toutes les passes

### 25.1. Le principe

Une seule présence d'`ExpressionKind::Error` dans l'AST ne doit **pas** :
- faire paniquer le sema
- faire échouer complètement la construction du HIR
- cacher tous les diagnostics du reste du fichier

Elle doit produire localement un `HirExprKind::Error` + accumuler une erreur + laisser le reste marcher.

### 25.2. Audit systématique requis

Pour chaque passe, vérifier le comportement face à un AST troué :

| Passe | Comportement actuel | Comportement cible |
|-------|---------------------|---------------------|
| `pass1_declare` | Panics probablement sur `DeclarationKind::Error` | Skip gracieusement, continue |
| `pass2_typecheck::expr` | Déjà OK : `ExpressionKind::Error` → `HirExpr::error` | Vérifier que c'est cohérent partout |
| `pass2_typecheck::stmt` | Probablement pas câblé pour `StatementKind::Error` | Ajouter un match arm qui produit `HirStmtKind::Error` ou equivalent |
| `pass3_exceptions` | Utilise `HirVisitor` qui ignore `Error` → OK | Ajouter un test |
| `axle_memory` (Pass 6) | Inconnu — pas encore implémenté sur HIR | Quand porté, ajouter la tolérance dès le début |
| `axle_codegen` | `HirExprKind::Error` → retourner `Unsupported` | Cf. audit V3 §10.5 |

### 25.3. La règle d'or

**Une passe qui walke un nœud `Error` ne doit produire qu'un `Error` dans sa sortie, sans abort global.** Exemple :

```rust
// Dans pass2_typecheck/expr/mod.rs
pub fn convert_expression(ctx: &mut SemaCtx, e: &AstExpression) -> HirExpr {
    match &e.kind {
        // ...variantes normales...

        // AST Error → HIR Error, pas de diagnostic supplémentaire
        // (le parser l'a déjà reporté)
        ExpressionKind::Error { .. } => ctx.mk_error(e.span, HirType::Unit),
    }
}
```

### 25.4. Variantes Error manquantes côté HIR

L'audit V3 indique que `HirExprKind::Error` existe. À vérifier pour `HirStmt` :

```rust
// axle_hir/src/stmt.rs
pub enum HirStmtKind {
    // ...existants...
    /// Statement avec trou — le parser a reporté l'erreur, sema la propage.
    Error,
}
```

`HirTypeDef::Error` est-il nécessaire ? Non — si une déclaration est trouée, on ne pousse simplement pas de `HirTypeDef` dans `HirProgram.types`. Ça veut dire que les références à ce type devront produire des diagnostics "type inconnu" en aval. C'est OK.

### 25.5. Règle pour codegen

En mode **LSP** on ne fait pas le codegen (donc peu importe). En mode **build**, si `ctx.errors` est non-vide, on **refuse** le codegen (ce qui est déjà le cas). Mais en mode **analyse LSP**, on veut les diagnostics sans empêcher la construction du HIR partiel.

Solution : `axle_sema::analyze` retourne **toujours** un HIR (potentiellement troué) **plus** un vec d'erreurs. Le caller décide s'il continue ou pas.

```rust
// axle_sema/src/lib.rs
pub struct AnalysisOutput {
    pub program: HirProgram,          // toujours produit
    pub errors: Vec<SemanticError>,   // peut être non-vide
}

pub fn analyze(
    ast: &AstProgram,
    stdlib_meta: &StdlibMetadata,
) -> AnalysisOutput;
```

**Plus de `Result`.** Cohérent avec la signature du parser (§24.2).

Le caller fait :
```rust
let output = axle_sema::analyze(&ast, &meta);
if output.errors.is_empty() {
    // compile to LLVM
    let module = axle_codegen::compile(&output.program, &meta, opts)?;
} else {
    // LSP path : utiliser output.program pour hover/completion, output.errors pour diagnostics
}
```

### 25.6. Tests

```rust
#[test]
fn error_node_in_expr_doesnt_block_analysis() {
    let ast = parse_with_trailing_dot();  // produit un AST avec FieldAccess { field: "" }
    let output = analyze(&ast, &StdlibMetadata::empty());
    // L'analyse doit terminer, le HIR doit contenir la fonction complète
    assert!(!output.program.functions.is_empty());
}

#[test]
fn cascade_errors_dont_abort() {
    let ast = parse_with_three_separate_errors();
    let output = analyze(&ast, &StdlibMetadata::empty());
    // On doit avoir au moins 3 erreurs (pas qu'une)
    assert!(output.errors.len() >= 3);
}
```

### 25.7. Coût

**3-5 jours** : auditer chaque fichier `hir_builder/expr/*.rs` et `stmt/*.rs`, vérifier les branches, ajouter les arms manquants, passer de `Result` à `AnalysisOutput` dans la signature publique.

---

<a id="26-span-index"></a>

## 26. SpanIndex — lookup `(file, offset) → HirNodeRef`

### 26.1. Le problème

Le LSP reçoit une requête `hover` à la ligne 42, colonne 15 de `main.axle`. Il doit :
1. Convertir `(42, 15)` → offset dans le fichier (facile via `SourceMap`)
2. Trouver le **HirNode le plus spécifique** qui contient cet offset
3. Récupérer son type / signature / doc pour l'afficher

L'étape 2 demande un **index inverse** `offset → HirNode`. Sans index, il faut walker tout le HIR linéairement à chaque hover (lent).

### 26.2. Structure

```rust
// axle_hir/src/index.rs (nouveau module)
use crate::*;
use axle_common::Span;

/// Identifiant stable d'un nœud HIR, utilisable comme clé de map
/// et comme handle pour retrouver le nœud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HirNodeRef {
    /// Top-level : directement dans HirProgram.
    Function(FunctionId),
    TypeDef(TypeId),
    Lambda(LambdaId),

    /// À l'intérieur d'une fonction/lambda. Le u32 est un chemin stable
    /// dans l'arbre (pré-ordre de visite), alloué pendant le build.
    Expr { owner: HirOwner, node: HirNodeId },
    Stmt { owner: HirOwner, node: HirNodeId },

    /// Paramètre d'une fonction.
    Parameter { owner: HirOwner, param: ParamId },

    /// Local déclarée dans une fonction.
    Local { owner: HirOwner, local: LocalId },

    /// Champ d'une classe/struct.
    Field { ty: TypeId, index: u32 },

    /// Méthode d'une classe.
    Method { class: TypeId, method: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HirOwner {
    Function(FunctionId),
    Lambda(LambdaId),
}

/// Index permettant de retrouver le nœud HIR le plus spécifique à un offset.
#[derive(Debug, Default)]
pub struct SpanIndex {
    /// Entries triées par (source, start) croissants, secondairement par
    /// (-end) pour que les nœuds les plus "enclosing" viennent en dernier.
    /// La recherche fait une binary search + linear walk sur les overlaps.
    entries: Vec<SpanEntry>,
}

#[derive(Debug, Clone)]
struct SpanEntry {
    pub span: Span,
    pub node: HirNodeRef,
}

impl SpanIndex {
    /// Retourne le nœud le plus spécifique contenant `offset` dans `file`.
    pub fn node_at(&self, file: SourceId, offset: u32) -> Option<HirNodeRef> {
        let candidates = self.entries.iter().filter(|e| {
            e.span.source == file && e.span.start.0 <= offset && offset < e.span.end.0
        });
        candidates.min_by_key(|e| e.span.end.0 - e.span.start.0).map(|e| e.node)
    }

    /// Tous les nœuds contenant l'offset, du plus large au plus spécifique.
    pub fn ancestors_at(&self, file: SourceId, offset: u32) -> Vec<HirNodeRef> {
        let mut v: Vec<_> = self.entries.iter()
            .filter(|e| e.span.source == file && e.span.start.0 <= offset && offset < e.span.end.0)
            .collect();
        v.sort_by_key(|e| std::cmp::Reverse(e.span.end.0 - e.span.start.0));
        v.into_iter().map(|e| e.node).collect()
    }
}
```

### 26.3. Construction

Un visiteur pendant (ou après) `build_hir` :

```rust
// axle_sema/src/indexes/span_index_builder.rs
use axle_hir::index::{HirNodeRef, HirOwner, SpanEntry, SpanIndex};
use axle_hir::visitor::HirVisitor;

pub struct SpanIndexBuilder {
    entries: Vec<SpanEntry>,
    current_owner: Option<HirOwner>,
}

impl SpanIndexBuilder {
    pub fn build(hir: &HirProgram) -> SpanIndex {
        let mut b = Self { entries: Vec::new(), current_owner: None };
        for f in &hir.functions {
            b.entries.push(SpanEntry {
                span: f.span,
                node: HirNodeRef::Function(f.id),
            });
            for p in &f.params {
                b.entries.push(SpanEntry {
                    span: p.span,
                    node: HirNodeRef::Parameter { owner: HirOwner::Function(f.id), param: p.id },
                });
            }
            for local in &f.locals {
                b.entries.push(SpanEntry {
                    span: local.span,
                    node: HirNodeRef::Local { owner: HirOwner::Function(f.id), local: local.id },
                });
            }
            b.current_owner = Some(HirOwner::Function(f.id));
            b.visit_block(&f.body);
        }
        for lambda in &hir.lambdas {
            b.current_owner = Some(HirOwner::Lambda(lambda.id));
            b.visit_block(&lambda.body);
        }
        SpanIndex { entries: b.entries }
    }
}

impl HirVisitor for SpanIndexBuilder {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let Some(owner) = self.current_owner {
            self.entries.push(SpanEntry {
                span: e.span,
                node: HirNodeRef::Expr { owner, node: e.id },
            });
        }
        axle_hir::visitor::walk_hir_expr(self, e);
    }
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let Some(owner) = self.current_owner {
            self.entries.push(SpanEntry {
                span: s.span,
                node: HirNodeRef::Stmt { owner, node: s.id },
            });
        }
        axle_hir::visitor::walk_hir_stmt(self, s);
    }
}
```

Construction en O(N) où N = nombre de nœuds HIR. Pour un fichier de 1 000 lignes : ~5 000 nœuds, ~5 ms à builder. Négligeable.

### 26.4. Stockage

Le `SpanIndex` est par fichier. L'API principale sur `AnalysisOutput` expose :

```rust
pub struct AnalysisOutput {
    pub program: HirProgram,
    pub errors: Vec<SemanticError>,
    pub span_indexes: HashMap<SourceId, SpanIndex>,
}
```

Ou, mieux, calculé paresseusement par le LSP via une query salsa (§29).

### 26.5. Résolution reverse : `HirNodeRef → nœud réel`

Pour que le LSP fasse quelque chose avec le `HirNodeRef` retourné, il doit pouvoir remonter au nœud. Ajouter des méthodes à `HirProgram` :

```rust
impl HirProgram {
    pub fn resolve_node(&self, r: HirNodeRef) -> Option<HirNode<'_>> {
        match r {
            HirNodeRef::Function(id) => Some(HirNode::Function(self.function(id))),
            HirNodeRef::TypeDef(id) => Some(HirNode::TypeDef(self.type_def(id))),
            HirNodeRef::Lambda(id) => Some(HirNode::Lambda(self.lambda(id))),
            HirNodeRef::Expr { owner, node } => {
                let body = self.owner_body(owner)?;
                walk_to_find_expr(body, node).map(HirNode::Expr)
            }
            HirNodeRef::Stmt { owner, node } => {
                let body = self.owner_body(owner)?;
                walk_to_find_stmt(body, node).map(HirNode::Stmt)
            }
            HirNodeRef::Parameter { owner, param } => {
                self.function_or_lambda(owner)?.params.iter().find(|p| p.id == param).map(HirNode::Parameter)
            }
            HirNodeRef::Local { owner, local } => {
                self.function_or_lambda(owner)?.locals.iter().find(|l| l.id == local).map(HirNode::Local)
            }
            HirNodeRef::Field { ty, index } => {
                let def = self.type_def(ty);
                if let HirTypeDef::Class { fields, .. } | HirTypeDef::Struct { fields, .. } = def {
                    fields.get(index as usize).map(HirNode::Field)
                } else { None }
            }
            HirNodeRef::Method { class, method } => {
                let def = self.type_def(class);
                if let HirTypeDef::Class { methods, .. } = def {
                    methods.get(method as usize).map(|id| HirNode::Function(self.function(*id)))
                } else { None }
            }
        }
    }

    fn owner_body(&self, owner: HirOwner) -> Option<&HirBlock> {
        match owner {
            HirOwner::Function(id) => Some(&self.function(id).body),
            HirOwner::Lambda(id) => Some(&self.lambda(id).body),
        }
    }
}

pub enum HirNode<'a> {
    Function(&'a HirFunction),
    TypeDef(&'a HirTypeDef),
    Lambda(&'a HirLambda),
    Expr(&'a HirExpr),
    Stmt(&'a HirStmt),
    Parameter(&'a HirParameter),
    Local(&'a HirLocal),
    Field(&'a HirField),
}
```

### 26.6. Tests

```rust
#[test]
fn node_at_finds_innermost_expr() {
    let src = "fn f() { let x = 1 + 2; }";
    let (hir, index) = analyze_with_index(src);
    // Offset pointe sur le `1`
    let offset_of_1 = src.find('1').unwrap() as u32;
    let node = index.node_at(SourceId(0), offset_of_1).unwrap();
    // On doit tomber sur l'IntLiteral, pas sur l'ArithBinary englobant
    let resolved = hir.resolve_node(node).unwrap();
    assert!(matches!(resolved, HirNode::Expr(e) if matches!(e.kind, HirExprKind::IntLiteral(1))));
}

#[test]
fn ancestors_at_returns_enclosing_hierarchy() {
    let src = "fn f() { let x = (1 + 2) * 3; }";
    let (_, index) = analyze_with_index(src);
    let offset_of_1 = src.find('1').unwrap() as u32;
    let anc = index.ancestors_at(SourceId(0), offset_of_1);
    // Du plus large au plus spécifique : Function → Stmt → Expr(mul) → Expr(add) → IntLiteral
    assert!(anc.len() >= 4);
}
```

### 26.7. Coût

**3-4 jours** : ajouter `HirNodeRef` et `SpanIndex` au crate `axle_hir`, écrire le builder, wire dans `analyze()`, tests.

---

<a id="27-symbol-index"></a>

## 27. SymbolIndex — lookup pour completion

### 27.1. Le problème

L'utilisateur tape `pr` dans son éditeur. Le LSP doit proposer `print`, `println`. Cela demande :
1. Récupérer tous les symboles **visibles au point d'insertion**
2. Filtrer par préfixe (`pr`)
3. Retourner une liste enrichie (type, signature, doc)

Étape 1 sans index = walker tous les scopes à chaque frappe. Pénible pour un gros fichier.

### 27.2. Les trois niveaux de symboles

**Niveau global** (par projet/crate, change rarement) :
- Fonctions top-level user
- Types user (struct, class, interface, enum, alias)
- Fonctions stdlib exposées par la prelude
- Constantes top-level (futur)

**Niveau fonction** (par fonction, change à chaque édition de la fonction) :
- Paramètres
- Variables locales **dans le scope actuel** (tenant compte du shadowing)

**Niveau type** (pour completion sur `x.`) :
- Fields (publics, privés visibles selon le module)
- Méthodes

### 27.3. Structure

```rust
// axle_hir/src/symbol_index.rs
#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub ty: Option<HirType>,
    pub signature: Option<String>,          // rendu lisible
    pub doc: Option<String>,                // futur
    pub definition_span: Option<Span>,
    pub is_reserved: bool,                  // true pour prelude / __ident
}

#[derive(Debug, Clone, Copy)]
pub enum SymbolKind {
    Function,
    Parameter,
    Local,
    Type,
    Field,
    Method,
    Constructor,
    Destructor,
    EnumVariant,
    Builtin,
}

#[derive(Debug, Default)]
pub struct GlobalSymbolIndex {
    /// Tous les symboles top-level + prelude, lookup par nom.
    /// Plusieurs symboles peuvent avoir le même nom (méthode vs fonction).
    by_name: HashMap<String, Vec<Symbol>>,
    /// Pour completion par préfixe : trie structure.
    trie: PrefixTrie,
}

impl GlobalSymbolIndex {
    pub fn build(hir: &HirProgram, meta: &StdlibMetadata) -> Self { ... }
    pub fn lookup(&self, name: &str) -> &[Symbol] { ... }
    pub fn complete(&self, prefix: &str, limit: usize) -> Vec<Symbol> { ... }
}
```

`PrefixTrie` peut être naïf au début (juste un `Vec<String>` trié + binary search du préfixe). Optimiser si la perf devient un problème.

### 27.4. Scope local au point d'insertion

C'est **par point**, donc pas caché comme structure persistante. Le LSP appelle :

```rust
// axle_sema/src/indexes/local_scope.rs
pub fn scope_at(
    hir: &HirProgram,
    index: &SpanIndex,
    file: SourceId,
    offset: u32,
) -> Vec<Symbol> {
    // 1. Trouver la fonction enclosing
    let anc = index.ancestors_at(file, offset);
    let owner = anc.iter().find_map(|r| match r {
        HirNodeRef::Function(id) => Some(HirOwner::Function(*id)),
        HirNodeRef::Lambda(id) => Some(HirOwner::Lambda(*id)),
        _ => None,
    })?;

    // 2. Lister les params
    let mut symbols = Vec::new();
    match owner {
        HirOwner::Function(id) => {
            let f = hir.function(id);
            for p in &f.params { symbols.push(Symbol::from_param(p)); }
            // 3. Lister les locales dont le scope commence avant `offset`
            //    et ne se termine pas avant (shadow = le plus récent gagne)
            for l in &f.locals {
                if l.span.start.0 <= offset {
                    symbols.push(Symbol::from_local(l));
                }
            }
        }
        HirOwner::Lambda(id) => { /* idem */ }
    }

    // Dedup par nom (plus récent gagne = shadowing)
    dedup_by_name(symbols)
}
```

### 27.5. Completion sur `x.` — membres d'un type

```rust
// axle_sema/src/indexes/type_members.rs
pub fn members_of_type(hir: &HirProgram, ty: &HirType) -> Vec<Symbol> {
    // Peeler HeapOwned<T> / HeapShared<T> / ... pour atteindre le type concret
    let user_id = peel_to_user(ty)?;
    let def = hir.type_def(user_id);
    let mut syms = Vec::new();
    match def {
        HirTypeDef::Class { fields, methods, .. } => {
            for f in fields {
                syms.push(Symbol { name: f.name.clone(), kind: SymbolKind::Field, ty: Some(f.ty.clone()), ..Default::default() });
            }
            for &mfid in methods {
                let mf = hir.function(mfid);
                syms.push(Symbol { name: method_name_only(&mf.name), kind: SymbolKind::Method, ty: None, signature: Some(render_signature(mf)), ..Default::default() });
            }
        }
        HirTypeDef::Struct { fields, .. } => { /* idem sans méthodes */ }
        _ => {}
    }
    syms
}
```

### 27.6. Intégration

L'output de `analyze` expose l'index global :

```rust
pub struct AnalysisOutput {
    pub program: HirProgram,
    pub errors: Vec<SemanticError>,
    pub span_indexes: HashMap<SourceId, SpanIndex>,
    pub global_symbols: GlobalSymbolIndex,     // NEW
}
```

Le LSP construit le scope local à la volée via `scope_at`.

### 27.7. Coût

**4-5 jours** : construction `GlobalSymbolIndex`, tests, API `scope_at`, API `members_of_type`, intégration.

---

<a id="28-reference-index"></a>

## 28. Reference index — find references / rename

### 28.1. Le besoin

Pour "find all references to symbol X" ou "rename X to Y partout" :

```rust
// axle_hir/src/reference_index.rs
#[derive(Debug, Default)]
pub struct ReferenceIndex {
    /// declaration_ref → usage_spans
    refs: HashMap<HirNodeRef, Vec<UsageSite>>,
}

#[derive(Debug, Clone)]
pub struct UsageSite {
    pub span: Span,
    pub file: SourceId,
    pub kind: UsageKind,    // Read / Write / Call / TypeRef
}

#[derive(Debug, Clone, Copy)]
pub enum UsageKind {
    Read,      // foo.bar  (pas d'affectation)
    Write,     // foo.bar = 5
    Call,      // foo()
    TypeRef,   // `T` dans un type
}
```

### 28.2. Construction

Un visiteur qui walke le HIR et enregistre chaque référence :

```rust
impl HirVisitor for ReferenceIndexBuilder {
    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Local(id) => self.record_read(HirNodeRef::Local { owner: self.cur_owner, local: *id }, e.span),
            HirExprKind::Param(id) => self.record_read(HirNodeRef::Parameter { owner: self.cur_owner, param: *id }, e.span),
            HirExprKind::Call { target, .. } => {
                let callee_ref = match target {
                    HirCallTarget::Function(id) => Some(HirNodeRef::Function(*id)),
                    HirCallTarget::Method { class, method } => Some(HirNodeRef::Method { class: *class, method: *method }),
                    _ => None,
                };
                if let Some(r) = callee_ref {
                    self.record(r, e.span, UsageKind::Call);
                }
            }
            HirExprKind::Field { origin, index, .. } => {
                self.record(HirNodeRef::Field { ty: *origin, index: *index }, e.span, UsageKind::Read);
            }
            _ => {}
        }
        walk_hir_expr(self, e);
    }
}
```

### 28.3. API

```rust
impl ReferenceIndex {
    pub fn references_to(&self, node: HirNodeRef) -> &[UsageSite] {
        self.refs.get(&node).map(Vec::as_slice).unwrap_or(&[])
    }
}
```

### 28.4. Coût

**3-4 jours** : construction + tests unitaires (lookup correct, shadowing correct, types refs).

---

<a id="29-salsa-ready"></a>

## 29. API salsa-ready — queries canoniques

### 29.1. Le principe

Un framework de computation incrémentale comme `salsa` a besoin que chaque "query" soit :
1. **Pure** (même inputs → même output)
2. Travailler sur des **inputs immutables wrappés en `Arc`**
3. Retourner des **outputs immutables wrappés en `Arc`**
4. Ne pas dépendre de state caché hors de ses inputs

L'audit V3 produit déjà un HIR immutable. Il faut **auditer** les fonctions publiques pour qu'elles remplissent ces 4 critères.

### 29.2. API cible

```rust
// axle_parser/src/lib.rs
pub fn parse(source_id: SourceId, text: Arc<String>) -> ParseResult;

// axle_sema/src/lib.rs
pub fn analyze(
    ast: Arc<AstProgram>,
    stdlib_meta: Arc<StdlibMetadata>,
) -> AnalysisOutput;

// axle_hir helpers
pub fn build_span_index(hir: Arc<HirProgram>) -> Arc<SpanIndex>;
pub fn build_symbol_index(hir: Arc<HirProgram>, meta: Arc<StdlibMetadata>) -> Arc<GlobalSymbolIndex>;
pub fn build_reference_index(hir: Arc<HirProgram>) -> Arc<ReferenceIndex>;
```

Tout input = `Arc<T>`. Tout output = `Arc<T>` si ça vaut la peine d'être caché.

### 29.3. Interdictions

- **Pas de `&'static Mutex<...>`** dans `axle_sema` ou `axle_hir`. Aucun state global caché.
- **Pas de `thread_local!`** dans la chaîne analyse (runtime a le droit, ex: arena).
- **Pas de lecture du filesystem** depuis `parse` ou `analyze`. Tout passe par des strings en arg.
- **Pas de `rand`** ou autre non-déterminisme.

### 29.4. Audit à faire sur V3

Vérifier item par item :

| Site | Problème potentiel | Fix |
|------|---------------------|-----|
| `SemaCtx::new` | OK — pas de state global | — |
| `SemaCtx::with_stdlib_metadata` | Prend par valeur, devrait prendre `Arc` | Changer signature |
| `analyze_with_stdlib` | Idem | Idem |
| `axle_parser::parse` | Prend `&str`, bon pour l'instant | Option : accepter `Arc<String>` en version salsa-oriented |
| `axle_codegen::compile` | Pas besoin d'être salsa — pas appelé par le LSP | OK |
| `axle_stdlib::stdlib_metadata()` | Singleton statique via `OnceLock` | Expose via `Arc<StdlibMetadata>` retourné par `get()` |

### 29.5. Note importante

On **n'ajoute pas** salsa au workspace dans V3.1. On s'assure juste que si/quand on l'ajoute (dans `axle_lsp`), aucune signature ne force de refactor. V3.1 rend salsa **possible**, pas obligatoire.

### 29.6. Coût

**1 semaine** : audit des signatures, migration vers `Arc`, tests de non-régression. Faible risque.

---

<a id="30-unsaved"></a>

## 30. Gestion du code "unsaved"

### 30.1. Le problème

Quand un utilisateur édite un fichier dans VSCode **sans sauvegarder**, le LSP doit utiliser la version **in-memory** de l'éditeur, pas celle du disque. Ça implique que `SourceMap` ne doit pas lire le filesystem — il doit accepter que le texte d'un `SourceFile` soit fourni par un caller externe.

### 30.2. Structure actuelle

```rust
// axle_common/src/source.rs — déjà prévu dans l'audit V3 §5
pub struct SourceFile {
    pub id: SourceId,
    pub path: PathBuf,
    pub text: String,
    pub line_starts: Vec<u32>,
}

impl SourceMap {
    pub fn add_file(&mut self, path: PathBuf, text: String) -> SourceId { ... }
}
```

C'est **déjà** bon pour le cas unsaved : le caller fournit le `text`. Pas besoin de lecture disque.

### 30.3. Ajout pour LSP : versioning

Le LSP a besoin de savoir **quelle version** du fichier il analyse (pour éviter de confondre avec une version plus récente déjà envoyée par l'éditeur).

```rust
pub struct SourceFile {
    pub id: SourceId,
    pub path: PathBuf,
    pub text: Arc<String>,       // Arc pour sharing avec salsa
    pub line_starts: Arc<Vec<u32>>,
    pub version: u64,             // NEW — incrémenté à chaque update
}

impl SourceMap {
    /// Mise à jour : si le path existe déjà, réutilise le SourceId
    /// et incrémente la version. Sinon, nouveau SourceId.
    pub fn upsert_file(&mut self, path: PathBuf, text: Arc<String>) -> SourceId {
        if let Some(sf) = self.files.iter_mut().find(|f| f.path == path) {
            sf.text = text.clone();
            sf.line_starts = Arc::new(compute_line_starts(&sf.text));
            sf.version += 1;
            sf.id
        } else {
            let id = SourceId(self.files.len() as u32);
            let line_starts = Arc::new(compute_line_starts(&text));
            self.files.push(SourceFile { id, path, text, line_starts, version: 0 });
            id
        }
    }
}
```

### 30.4. Séparation disque / éditeur

Le LSP maintient **deux états** :
- Le `SourceMap` officiel utilisé par les queries
- Une map `PathBuf → VersionedText` alimentée par `didOpen` / `didChange` / `didSave`

Quand un request arrive, le LSP synchronise :
```
1. Pour chaque path dans le "didChange buffer" :
   sourceMap.upsert_file(path, text_from_editor)
2. Lance la query
3. Retourne le résultat
```

### 30.5. Coût

**2 jours** : ajout du champ `version`, méthode `upsert_file`, migration des call sites.

---

<a id="31-text-sync"></a>

## 31. Text sync via Rope — préparer les deltas

### 31.1. Le problème

LSP envoie des deltas type « à la ligne 42 col 15, supprime 3 chars, insère 'foo' ». Gérer ça avec un `String` :
1. Convertir (line, col) → offset absolu
2. `str.replace_range(offset..offset+3, "foo")`
3. Si le texte fait 100 kloc : `replace_range` est O(N), alloue un nouveau String

Pour 50 touches/seconde sur un gros fichier : lent.

### 31.2. Solution : Rope

Une **rope** (arbre équilibré de segments de texte) supporte :
- Insertion/deletion en O(log N)
- Accès line/col → offset en O(log N)
- Hash stable (pour détecter "pas de changement réel")
- Sharing structurel entre versions (via `Arc`)

Le crate `ropey` est la référence. Utilisé par rust-analyzer, helix, zed.

### 31.3. API

```rust
// axle_common/src/text_buffer.rs (nouveau)
use ropey::Rope;

#[derive(Debug, Clone)]
pub struct TextBuffer {
    rope: Rope,
    version: u64,
}

impl TextBuffer {
    pub fn new(text: &str) -> Self {
        Self { rope: Rope::from_str(text), version: 0 }
    }

    pub fn apply_edit(&mut self, edit: TextEdit) {
        let start = self.position_to_offset(edit.start);
        let end = self.position_to_offset(edit.end);
        self.rope.remove(start..end);
        if !edit.text.is_empty() {
            self.rope.insert(start, &edit.text);
        }
        self.version += 1;
    }

    pub fn apply_edits(&mut self, edits: &[TextEdit]) {
        // Les appliquer en ordre inverse pour que les offsets restent valides.
        let mut sorted: Vec<_> = edits.iter().cloned().collect();
        sorted.sort_by(|a, b| b.start.cmp(&a.start));
        for e in sorted { self.apply_edit(e); }
    }

    pub fn to_string(&self) -> String { self.rope.to_string() }
    pub fn as_arc_string(&self) -> Arc<String> { Arc::new(self.rope.to_string()) }

    pub fn position_to_offset(&self, p: Position) -> usize {
        self.rope.line_to_char(p.line as usize) + p.character as usize
    }

    pub fn offset_to_position(&self, off: usize) -> Position {
        let line = self.rope.char_to_line(off);
        let character = off - self.rope.line_to_char(line);
        Position { line: line as u32, character: character as u32 }
    }
}

#[derive(Debug, Clone)]
pub struct TextEdit {
    pub start: Position,
    pub end: Position,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}
```

### 31.4. Où placer ça

**Recommandation** : dans `axle_common` en tant que module `text_buffer`, gated derrière une feature optionnelle `rope` pour garder la dépendance `ropey` non-obligatoire :

```toml
# axle_common/Cargo.toml
[features]
default = []
rope = ["dep:ropey"]

[dependencies]
ropey = { version = "1.6", optional = true }
```

Les consommateurs non-LSP (codegen, sema, tests) ne paient pas la dépendance.

### 31.5. Coût

**2-3 jours** : implémentation, tests, intégration avec `SourceMap::upsert_file`.

---

<a id="32-cancellation"></a>

## 32. Cancellation-awareness

### 32.1. Le problème

L'utilisateur tape rapidement. Après 5 frappes, il y a 5 requests `textDocument/didChange` empilées. Le LSP lance l'analyse de la 1ère, pendant qu'elle tourne, la 2ᵉ arrive, puis la 3ᵉ. Sans cancellation :
- Les 5 analyses tournent en parallèle
- Les diagnostics publiés sont ceux de la 1ère (obsolètes quand ils arrivent)
- Le CPU explose

Avec cancellation, quand la 2ᵉ arrive, on **interrompt** la 1ère.

### 32.2. Design cible

Pour que `analyze` puisse être interrompue, elle doit vérifier un flag à intervalles réguliers :

```rust
// axle_sema/src/cancellation.rs (nouveau)
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    inner: Arc<AtomicBool>,
}

impl CancellationToken {
    pub fn new() -> Self { Self::default() }
    pub fn cancel(&self) { self.inner.store(true, Ordering::Release); }
    pub fn is_cancelled(&self) -> bool { self.inner.load(Ordering::Acquire) }
    pub fn check(&self) -> Result<(), Cancelled> {
        if self.is_cancelled() { Err(Cancelled) } else { Ok(()) }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Cancelled;
```

### 32.3. Intégration dans `analyze`

```rust
pub fn analyze_cancellable(
    ast: Arc<AstProgram>,
    meta: Arc<StdlibMetadata>,
    cancel: CancellationToken,
) -> Result<AnalysisOutput, Cancelled> {
    let mut ctx = SemaCtx::with_stdlib_metadata(meta);
    ctx.cancel = cancel.clone();

    pass1_declare::run(&mut ctx, &ast);
    cancel.check()?;

    pass2_typecheck::run(&mut ctx, &ast);
    cancel.check()?;

    pass3_exceptions::run(&mut ctx);
    cancel.check()?;

    let span_indexes = build_span_indexes(&ctx.program);
    cancel.check()?;

    Ok(AnalysisOutput {
        program: ctx.program,
        errors: ctx.errors,
        span_indexes,
        global_symbols: build_symbol_index(&ctx.program, &ctx.stdlib_meta),
    })
}

// Wrapper sans cancel pour compatibilité avec build non-LSP
pub fn analyze(ast: Arc<AstProgram>, meta: Arc<StdlibMetadata>) -> AnalysisOutput {
    analyze_cancellable(ast, meta, CancellationToken::new()).unwrap()
}
```

### 32.4. Points de check

À l'intérieur d'une passe (pas juste entre passes) : checker régulièrement, par exemple tous les 256 nœuds visités. Le coût d'une `AtomicBool::load(Acquire)` est négligeable.

```rust
// axle_sema/src/pass2_typecheck/function.rs
pub fn convert(ctx: &mut SemaCtx, decl: &AstFunctionDecl, span: Span) -> HirFunction {
    if ctx.cancel_counter() % 256 == 0 {
        ctx.cancel.check().unwrap_or_else(|_| panic!("cancelled"));
    }
    // ...
}
```

Ajuster le `% 256` selon les mesures.

### 32.5. Coût

**2-3 jours** : ajout du token, wiring dans les passes, tests (cancel pendant un analyze, vérifier qu'on s'arrête).

---

<a id="33-checklist-v31"></a>

## 33. Checklist V3.1 consolidée

À cocher en plus de la checklist V3 §22.

### 33.1. Parser

- [ ] `ParseResult { program, errors }` remplace `Result<Program, ParseError>`
- [ ] `ExpressionKind::Error { reason, partial }` supporte les sous-arbres partiels
- [ ] `StatementKind::Error` ajouté
- [ ] `DeclarationKind::Error` ajouté
- [ ] `ParseErrorKind` enum explicite (pas de string)
- [ ] Sync points documentés et testés : `;`, `}`, top-level keywords, `)`, `,`
- [ ] Cas spécial `foo.` → `FieldAccess { field: "" }` (pas Error)
- [ ] Cas spécial `foo(` avec args incomplets → flag détectable par le LSP
- [ ] Tests recovery : 8 scénarios minimum (stmt, expr, decl, field, method, import, class body, fn body)
- [ ] Les tests `compile_fail/*` adaptés pour lire `parse().errors`
- [ ] Les tests `compile_pass/*` vérifient `parse().errors.is_empty()`

### 33.2. Sema / HIR

- [ ] `HirStmtKind::Error` ajouté
- [ ] `axle_sema::analyze` retourne `AnalysisOutput`, pas `Result`
- [ ] `AnalysisOutput { program, errors, span_indexes, global_symbols }`
- [ ] Toutes les passes (pass1_declare, pass2_typecheck, pass3_exceptions) tolèrent les nœuds Error sans paniquer
- [ ] Tests « un Error ne bloque pas le reste » : 5 scénarios
- [ ] Tests « erreurs en cascade accumulent » : vérifie plusieurs erreurs dans un fichier
- [ ] `axle_hir::index::{HirNodeRef, HirOwner, SpanIndex}` ajouté
- [ ] `SpanIndexBuilder` implémente `HirVisitor`
- [ ] `HirProgram::resolve_node(HirNodeRef) -> Option<HirNode>` + `HirNode` enum
- [ ] Tests : `node_at` trouve le nœud le plus spécifique
- [ ] Tests : `ancestors_at` retourne la hiérarchie complète

### 33.3. Indexes

- [ ] `GlobalSymbolIndex` construit avec HIR + stdlib metadata
- [ ] `GlobalSymbolIndex::lookup(name)` et `complete(prefix)` fonctionnent
- [ ] `scope_at(hir, index, file, offset)` retourne les symboles visibles
- [ ] `members_of_type(hir, ty)` retourne fields + méthodes
- [ ] Shadowing respecté dans `scope_at` (plus récent gagne)
- [ ] Visibilité respectée dans `members_of_type` (privé / protégé / public)
- [ ] `ReferenceIndex` construit via visitor
- [ ] `ReferenceIndex::references_to(node)` retourne les `UsageSite`
- [ ] `UsageKind` différencie Read / Write / Call / TypeRef

### 33.4. Salsa-readiness

- [ ] `axle_parser::parse` accepte `Arc<String>` en plus de `&str`
- [ ] `axle_sema::analyze` accepte `Arc<AstProgram>` et `Arc<StdlibMetadata>`
- [ ] Pas de `static Mutex` / `OnceCell<T>` mutable dans sema
- [ ] `stdlib_metadata()` retourne `Arc<StdlibMetadata>` stable
- [ ] Zéro lecture de filesystem depuis `axle_sema`
- [ ] Zéro non-déterminisme (pas de `rand`, pas de `Instant::now`, pas de hash aléatoire)

### 33.5. Source tracking

- [ ] `SourceFile.text: Arc<String>`
- [ ] `SourceFile.version: u64` incrémenté par `upsert_file`
- [ ] `SourceMap::upsert_file` en plus de `add_file`
- [ ] `axle_common::text_buffer` avec `TextBuffer` et `TextEdit`
- [ ] Feature `rope` optionnelle (pas obligatoire pour CLI)
- [ ] `TextBuffer::apply_edits` gère les edits multiples dans le bon ordre
- [ ] `position_to_offset` / `offset_to_position` testés sur line endings Unix et CRLF

### 33.6. Cancellation

- [ ] `CancellationToken` dans `axle_sema`
- [ ] `analyze_cancellable` expose la cancellation
- [ ] `analyze` reste pour compat non-LSP
- [ ] Checks à chaque frontière de passe + tous les 256 nœuds visités
- [ ] Tests : cancel pendant l'analyse, vérifier interruption < 10 ms

### 33.7. Intégration

- [ ] Tous ces changements respectent les 57+ suites de tests existantes
- [ ] Nouveaux tests LSP-prep : 40+ au total (parser recovery + indexes + salsa-readiness)
- [ ] `README-LSP.md` à la racine qui liste les APIs LSP-friendly
- [ ] Le crate `axle_lsp` peut démarrer avec ces primitives sans refactor supplémentaire

---

## Conclusion V3.1

La V3.1 ajoute **4-6 semaines de travail** à la V3 initiale, mais **débloque entièrement** la construction du LSP qui suivrait.

**Sans V3.1, construire le LSP demande** :
- de backporter l'error recovery parser (impact AST + tous les tests)
- d'ajouter la tolérance aux `Error` dans toutes les passes (impact sema)
- de créer les indexes en parallèle du LSP (duplication)
- de rendre salsa possible rétroactivement (refactor des signatures)
- de gérer unsaved + rope + cancellation hors du crate `axle_lsp` (mauvais layering)

**Avec V3.1, construire le LSP demande** :
- d'ajouter le crate `axle_lsp`
- d'ajouter salsa et tower-lsp
- d'écrire les handlers LSP (completion, hover, goto-def) qui consomment les indexes déjà là
- estimation : ~5 semaines pour un LSP basique, ~10 semaines pour un LSP complet

L'effort V3.1 est **du one-shot** : fait une fois, jamais à refaire. L'effort LSP sans V3.1 serait du **refactor pendant** le build du LSP — coûteux en temps, risqué en régression.

**Recommandation** : intégrer V3.1 aux phases 7-10 de V3 (au moment du cleanup et des builders), pas comme phase séparée.

---

## Conclusion

L'architecture d'Axle a **deux couches** bien conçues et **deux couches à finir** :

**Bien conçues** :
- Le HIR (`axle_hir`) — types, expressions, program, stdlib_metadata, naming. Design propre, testé, utilisé.
- La bascule codegen AST → HIR — exécutée proprement, code legacy supprimé en un seul commit après parité.

**À finir** :
- **Le runtime** : arena, refcount, spawn sont des stubs. C'est la valeur proposition du langage, et elle est littéralement vide.
- **Le sema** : deux pipelines tournent en parallèle (legacy + hir_builder), la migration est inachevée, 4 sentinelles restent silencieuses.

Les **cinq refontes** (runtime réel, HIR-only sema, visiteur unique + builders, stdlib dynamique, pipeline mémoire) sont orthogonales. Chacune retire des classes entières de bugs : un match qui oublie un cas → le compilateur Rust refuse de compiler. Un id non résolu → le HIR ne se construit pas. Un pointeur flou → le HIR a 4 variantes distinctes. Une stratégie d'allocation → 4 variantes HIR distinctes, 4 impls codegen distinctes, 4 fonctions runtime distinctes.

Le plan en 13 phases préserve strictement les 57 suites de tests existantes et n'introduit aucun big-bang. Chaque phase tient en ~1-3 jours, peut être revue en PR, et laisse la codebase testable.

Le **constat structurel** : Axle est à **~70 % de sa valeur théorique**. Les 30 % restants sont concentrés dans l'arena/refcount. Tant que ces 30 % ne sont pas écrits, tout benchmark « Axle est X fois plus rapide qu'Y » est une projection, pas une mesure.

*Audit V3 produit le 20 avril 2026 — complément aux audits `AXLE_SEMA_CODEGEN_REARCHITECTURE.md` et `AXLE_SUIT_AUDIT_REPORT.md`.*
