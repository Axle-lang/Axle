# Rapport de consolidation — `axle_sema` & `axle_codegen`

> Mission : maintenance / consolidation (zéro nouvelle feature). Identification
> des problèmes structurels, algorithmiques, de workflow, d'architecture, de
> hiérarchie et de responsabilité ; anticipation des bugs latents (en priorité
> mémoire / pointeurs) ; proposition d'une architecture corrigée et d'un plan
> algorithmique complet.

---

## 0. Méthodologie & périmètre

### 0.1 Ce qui a été lu

- **Toute l'arborescence** de `crates/axle_sema/src` (209 fichiers de prod, ~41 000 lignes)
  et `crates/axle_codegen/src` (166 fichiers de prod, ~26 000 lignes).
- Les docs d'architecture sous `.claude/docs/` : `overview/{pipeline,crate-layout,philosophy}`,
  `sema/pipeline/*`, `codegen/pipeline/*`, `memory/**`, plus les modules de cleanup,
  drop, refcount, escape, auto-vectorisation.
- Les **23 watchdogs CI** (`tools/check_*.sh`) et le harnais de tests
  (`tests/samples/{compile_pass,compile_fail,pending_features}` — 351 + 127 + N fixtures `.axle`).

### 0.2 Ce qui n'a PAS pu être fait

- **Aucune compilation.** Le toolchain Rust + LLVM 18 (`llvm-sys`/`inkwell`) n'est pas
  installable dans l'environnement d'analyse (réseau restreint, LLVM 18 non
  compilable en temps raisonnable). **Toutes les conclusions sont issues d'analyse
  statique** : lecture du code, recherche de motifs, raisonnement sur les flux.
  → Les correctifs proposés devront être validés par `cargo test` + les watchdogs
  côté dépôt. Les rares points incertains sont explicitement marqués **`[à valider en build]`**.

### 0.3 Constat liminaire majeur — la codebase est mûre

**Les 23 watchdogs passent tous.** Concrètement, sont déjà garantis :

| Invariant vérifié par watchdog | Statut |
|---|---|
| Fichiers de prod ≤ 450 lignes | ✅ OK |
| Zéro `.unwrap()` / `panic!` / `todo!` / `unreachable!` en prod | ✅ OK |
| Symboles ABI centralisés (`axle_common::abi`) | ✅ OK |
| Labels LLVM centralisés (`axle_codegen::labels`) | ✅ OK |
| Messages d'erreur centralisés (factories `def_error!` / `error::msg::*`) | ✅ OK |
| Dispatchers exhaustifs (aucun `_ =>` sur `HirExprKind`/`HirStmtKind`) | ✅ OK |
| Layering L1→L4 sans cycle, `axle_codegen` sans dépendance `axle_ast`/`axle_sema` | ✅ OK |
| Pas de mirror d'état dans `EmitState` (CONV-004) | ✅ OK |
| Seuils dans `axle_common::limits` | ✅ OK |
| Pas de `Span::dummy()` / `TypeId(0)` en prod | ✅ OK |

**Conséquence directe sur ce rapport** : les problèmes restants ne sont pas des
« crash bugs » évidents ni du désordre de débutant. Ce sont des **dérives subtiles,
des duplications en zone critique, des invariants sous-spécifiés, et des incohérences
d'ordonnancement** — exactement la classe de défauts qui survit aux linters et qui
finit par produire un bug en prod six mois plus tard. Le rapport est calibré en
conséquence : honnête sur ce qui va déjà bien, chirurgical sur ce qui cloche.

> **Note d'intégrité intellectuelle.** Plusieurs pistes initialement suspectées se
> sont révélées **non problématiques** après lecture du code, et sont signalées comme
> telles plutôt que gonflées en faux constats (cf. §F et les encarts « FAUSSE PISTE »).
> Exemple : l'auto-vectoriseur exclut explicitement la division pour préserver la
> sémantique d'exception — c'est *correct*, pas un bug.

---

## 1. Synthèse exécutive — tableau des constats

Sévérité : 🔴 = risque de correction (mémoire / sémantique) · 🟠 = dette structurelle
à fort effet de levier · 🟡 = lisibilité / maintenabilité · 🔵 = doc/dérive.

| # | Thème | Constat | Sév. | Effort |
|---|---|---|---|---|
| **A1** | Cleanup | Ordre de drainage **inversé** entre `break`/`continue` (ffi→mutex) et `return`/`throw` (mutex→ffi) | 🔴 | S |
| **A2** | Cleanup | **4 piles parallèles** (`cleanup`/`defer`/`ffi`/`finally`) + 4 couples `depth()`/`flush_above()` quasi-identiques | 🟠 | M |
| **A3** | Mémoire | `emit_refcount_dec_slot` (array_free) **duplique** `emit_dec_with_drop` (refcount) → divergence sur correctif | 🔴 | S |
| **A4** | Mémoire | Free de string FFI **copié 3×** (dispatcher + 2× cleanup_chain) | 🟡 | S |
| **A5** | Drop | Doc périmé : `mod.rs` décrit un double-free `let a:T[]=b` « non corrigé » que le code corrige déjà ; edge `let a:T[]=param` à border | 🔵/🔴 | S |
| **B1** | Responsabilité | `current_function()` vit dans `termination.rs` ; **~6 sites le contournent** en réimplémentant `get_insert_block().and_then(get_parent)` | 🟠 | S |
| **B2** | Responsabilité | Erreur `REFCOUNT_DEC_NO_INSERT_BLOCK` **mal nommée**, réutilisée dans `array_free` (rien à voir avec un refcount) | 🟡 | XS |
| **B3** | Duplication | `lower_break` ≈ `lower_continue` (copie intégrale, seul le bloc cible diffère) | 🟡 | S |
| **C1** | Algo | `current_local()` fait un **scan linéaire O(L)** appelé dans le chemin chaud du GEP `arr[i]` (seul outlier d'une codebase O(1)) | 🟠 | S |
| **D1** | Invariant | `assert_topological` **plus faible que la doc** : « drop_insertion avant exception_check » non encodé en `requires` | 🟠 | S |
| **D2** | Orchestration | `run_all` répète **17×** `pass(); analyses_run.X=true;` alors que les checks sont data-driven (asymétrie) | 🟡 | M |
| **D3** | État mort | `DiagnosticToggle` / `PipelineConfig::diagnostics` **écrit jamais lu** | 🟡 | XS |
| **E1-5** | Doc | Dérives documentaires (`assert_clean` « four stacks » ↔ 5 ; auto_vectorize absent du Phase 4 ; fence « emitted » ; « both chains agree » oublie break/continue) | 🔵 | XS |

---

## 2. Points forts à préserver (calibrage)

Avant de corriger, il faut savoir ce qu'il ne faut **surtout pas** casser. Ces choix
sont excellents et doivent rester les piliers de la consolidation :

1. **Le découpage par thématique-action est déjà appliqué.** `hir_codegen/{alloc,exceptions,
   loops,mem,ops,optimization,...}/` avec sous-dossiers (`mem/index/`, `optimization/attrs/param_attrs/`)
   est exactement la granularité demandée. La consolidation **étend** ce modèle, elle ne le réinvente pas.

2. **La centralisation des erreurs est exemplaire.** La macro `def_error!` + un sous-module
   par famille (`error/msg/{ownership,flow,types,...}`) répond déjà pleinement à l'exigence
   « toutes les choses hardcodées dans des constantes centralisées ». **À reproduire**, pas à refaire.

3. **Le contrat « sema décide, codegen transcrit » est sain.** Les dispatchers exhaustifs +
   l'absence de walk HIR dans codegen (watchdog dédié) sont une garantie structurelle forte.
   Tous les correctifs ci-dessous **respectent** ce contrat.

4. **Le modèle mémoire est correct là où je l'ai vérifié.** Le refcount utilise
   `fetch_sub(Release)` + `fence(Acquire)` au dernier drop (runtime `refcount.rs:157-165`),
   exactement le motif `Arc::drop` de la std. Pas de data-race au last-drop. ✅

5. **Les caches codegen (-O0) sont bien pensés** : `BlockCaches` reproduit mem2reg/GVN à -O0,
   invalidation par changement de BB tracée par `load_cache_block`. `DenseMap` (Vec-backed,
   ids monotones) au lieu de `HashMap` est le bon choix.

---

## 3. Problèmes détaillés

### Bloc A — Cohérence du cleanup & sémantique mémoire *(priorité absolue)*

L'architecture de libération de ressources repose sur **deux mécanismes complémentaires**,
ce qui est sain en soi mais sous-documenté et incohérent dans les détails :

```
  ┌─────────────────────────────────────────────────────────────────┐
  │ MÉCANISME 1 — Drops de VALEURS (insérés par sema)                 │
  │ axle_sema::hir_passes::drop_insertion                            │
  │   Insère des HirStmt explicites aux bords de sortie :            │
  │   RefcountDec · Free · FreeArray · StackDtor · StringFree         │
  │   → placés en fall-through de bloc, avant Return, avant Break/    │
  │     Continue (emit_loop_exit_decs), avant Throw                  │
  └─────────────────────────────────────────────────────────────────┘
  ┌─────────────────────────────────────────────────────────────────┐
  │ MÉCANISME 2 — Cleanups LLVM-side (pilotés par codegen)           │
  │ axle_codegen::hir_codegen::ctx::cleanup_chain                    │
  │   4 piles ephémères vidées aux sorties abruptes :               │
  │   finally_stack · defer_stack · owned_ffi_strings · cleanup_stack │
  │   (= unlock mutex)                                                │
  └─────────────────────────────────────────────────────────────────┘
```

Le **Mécanisme 1** est correct : `drop_insertion::handle_stmt` couvre bien fall-through,
`Return` (avec hoist POD), `Break`/`Continue` (`emit_loop_exit_decs`) et `Throw`. La
déduplication anti-double-free sur les alias de tableaux (`owned_origins` + `collapse_eligible`)
fonctionne. **Le problème est dans le Mécanisme 2.**

---

#### 🔴 A1 — Ordre de drainage incohérent entre chemins de sortie

**Localisation :**
- `hir_codegen/exit.rs:84-87` (chemin `return` / tail-expr)
- `hir_codegen/ctx/cleanup/unwind_chain.rs:32-34` (chemin `throw`)
- `hir_codegen/stmt/break_continue.rs:36-38` et `63-65` (chemins `break` / `continue`)

**Preuve (extraits exacts) :**

```rust
// exit.rs — return / tail-expr
self.flush_pending_defers()?;          // 1. defers
self.emit_pending_cleanups()?;         // 2. unlock mutex
self.emit_owned_ffi_string_frees()?;   // 3. free strings FFI
emit_arena_reset_if_used(self)?;       // 4. arena

// unwind_chain.rs — throw  (IDENTIQUE à return)
cg.flush_pending_defers()?;            // 1. defers
cg.emit_pending_cleanups()?;           // 2. unlock mutex
cg.emit_owned_ffi_string_frees()?;     // 3. free strings FFI

// break_continue.rs — break ET continue  (ORDRE 2/3 INVERSÉ)
cg.flush_pending_defers_above_depth(...)?;          // 1. defers
cg.emit_owned_ffi_string_frees_above_depth(...)?;   // 2. free strings FFI  ← inversé
cg.emit_cleanups_above_depth(...)?;                 // 3. unlock mutex       ← inversé
```

**Analyse :** `return` et `throw` libèrent les **mutex avant** les strings FFI ;
`break`/`continue` libèrent les **strings FFI avant** les mutex. Or `unwind_chain.rs`
affirme noir sur blanc dans son doc-comment :

> *« Both chains now agree, so a `synchronized (m) { defer X; throw }` observes the
> same sequence on the throw path as a `return` taken from the same body. »*

…en **oubliant** que break/continue forment une **troisième chaîne** qui, elle, ne
s'accorde pas. La documentation se croit cohérente alors qu'elle ne l'est pas.

**Impact :** aujourd'hui probablement bénin (mutex et buffer FFI sont des ressources
indépendantes). Mais c'est précisément le genre d'incohérence qui devient un bug le
jour où une ressource du cleanup_stack dépendra d'un buffer FFI encore vivant (ou
l'inverse), p. ex. un futur cleanup « unlock puis flush d'un writer bufferisé ».
La prétention « canonique » est fausse → un mainteneur s'y fie à tort.

**Correctif :** **une seule** routine ordonnée, appelée par les 4 sorties (cf. §4.1 et §5.1).
On ne tolère plus *trois* implémentations de « la chaîne canonique ».

---

#### 🟠 A2 — Quadruple pile parallèle avec logique `depth/flush` quadruplée

**Localisation :** `hir_codegen/ctx/cleanup_chain.rs` (intégralité) + `emit_state.rs` (`ScopeStacks`).

**Constat :** quatre ressources scope-bound vivent chacune sur sa propre pile, et
chacune possède **son propre couple de méthodes quasi-identiques** :

| Ressource | Pile (`ScopeStacks`) | Profondeur | Vidage borné |
|---|---|---|---|
| `defer { … }` | `defer_stack` | `current_defer_depth()` | `flush_pending_defers_above_depth(floor)` |
| strings FFI | `owned_ffi_strings` | (len) | `emit_owned_ffi_string_frees_above_depth(floor)` |
| unlock mutex | `cleanup_stack` | `current_cleanup_depth()` | `emit_cleanups_above_depth(floor)` |
| `finally { … }` | `finally_stack` | `current_finally_depth()` | `emit_finallies_above_depth(floor)` |

Les quatre `current_*_depth()` sont la même opération (`.iter().map(len).sum()` ou `.len()`).
Les quatre `*_above_depth(floor)` ont la même ossature (itérer du sommet vers `floor`,
émettre, gérer le `current_block_is_terminated`). De plus, **chaque site de sortie abrupte
(break, continue, return, throw) doit appeler les quatre dans le bon ordre**, ordre qui
n'est encodé nulle part — il est ré-épelé à la main à chaque site (et A1 montre qu'on s'y trompe déjà).

**Impact :** ajouter une 5ᵉ ressource scope-bound (le code anticipe « release arena_refs
locaux ») oblige à : créer une pile, écrire 2 méthodes, **puis modifier les 4 sites de
sortie** sans en oublier un. C'est exactement le genre d'opération où l'on oublie le site
`throw` (ou `continue`) et où l'on introduit une fuite silencieuse.

**Correctif :** un **sous-système unifié** (trait `ScopedUnwind` + registre ordonné), cf. §4.1/§5.1.

---

#### 🔴 A3 — Duplication du *conditional-drop* refcount en zone mémoire critique

**Localisation :** `hir_codegen/alloc/refcount.rs::emit_dec_with_drop` vs
`hir_codegen/alloc/array_free.rs::emit_refcount_dec_slot`.

**Preuve :** le doc-comment d'`array_free.rs` l'admet explicitement :

> *« Mirrors `alloc::refcount::refcount_dec` minus the dtor lookup. »*

Les deux fonctions émettent le **même motif** : `axle_refcount_decrement` →
`icmp eq i32 %rc, 1` → `br drop_bb/end_bb` → (dtor optionnel) → `axle_shared_free` → `br end_bb`.
La seule différence est la recherche de destructeur (présente dans `refcount.rs`, absente
dans `array_free.rs` car « le dtor d'un élément en slot `Shared<T>` part par le drop du runtime »).

**Impact (le scénario que tu redoutes) :** ce motif encode l'invariant « le décrément
renvoie l'**ancien** compteur, donc `== 1` ⇒ on vient de tomber à zéro ⇒ drop ». Le jour
où l'on touche à cet invariant (changement d'ABI du décrément, ajout d'une barrière, passage
à `== 0`), on corrige **un** des deux sites et l'autre diverge silencieusement → soit
**double-free** (drop déclenché deux fois), soit **fuite** (drop jamais déclenché). Deux
copies d'une décision mémoire est une bombe à retardement.

**Correctif :** un helper unique `emit_refcount_release(cg, ptr, drop: DropAction)` où
`DropAction ∈ { SharedFreeOnly, DtorThenSharedFree(class) }`, cf. §5.2. `refcount.rs` et
`array_free.rs` l'appellent tous les deux. Une seule source de vérité pour le motif drop.

---

#### 🟡 A4 — Free de string FFI dupliqué 3×

**Localisation :**
- `hir_codegen/stmt/dispatcher.rs::lower_string_free`
- `hir_codegen/ctx/cleanup_chain.rs::emit_owned_ffi_string_frees`
- `hir_codegen/ctx/cleanup_chain.rs::emit_owned_ffi_string_frees_above_depth`

**Constat :** les trois émettent le **même** bloc :
`RuntimeCall::new(cg, abi::symbol::STRING_FREE, Void).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)`.
De plus, `emit_owned_ffi_string_frees()` **est** exactement
`emit_owned_ffi_string_frees_above_depth(0)` (la pile est plate, pas en frames) : la version
non bornée est du copier-coller pur de la version bornée avec `floor = 0`.

**Correctif :** un helper `emit_string_free(cg, ptr)` appelé par les trois ; et
`emit_owned_ffi_string_frees()` ⇒ `self.emit_owned_ffi_string_frees_above_depth(0)`.

---

#### 🔵/🔴 A5 — `drop_insertion/mod.rs` : doc périmé + edge `let a:T[] = param`

**Localisation :** `hir_passes/drop_insertion/mod.rs` (doc-comment « Aliasing trap »).

**Constat 1 (doc périmé, 🔵).** Le doc-comment dit :

> *« `let a : T[] = b;` … will free the same buffer at scope exit, producing a double-free.
> Today no production code hits this shape; if it ever does, the analysis needs an origin map… »*

Or `handle_stmt.rs` **implémente déjà** cette origin-map : pour un tableau heap,
`collapse_eligible = is_heap_array(...)`, on résout l'origine via `self.origins.resolve(init)`,
et si l'origine est déjà dans `owned_origins` on **n'enregistre pas** le second alias.
La protection existe ; le doc affirme le contraire. Un mainteneur qui lit ce doc croira
le double-free non résolu et risque soit de le « re-corriger » (régression), soit de
construire dessus une mauvaise hypothèse.

**Constat 2 (edge réel, 🔴 `[à valider]`).** L'origin-collapse protège `let a = b` quand
`b` est un **autre local enregistré**. Mais `let a : T[] = param;` (alias d'un **paramètre**) :
les paramètres ne sont jamais enregistrés pour cleanup (« le caller garde la propriété »),
donc `owned_origins` ne contient pas leur origine, donc `a` est enregistré et **libéré au
scope-exit** → on libère le buffer du caller ⇒ **double-free / use-after-free transfrontalier**.
Ceci n'est sûr que si le checker d'ownership (E0504 `own_from_borrow`, etc.) **rejette** un tel
alias non-`own` d'un paramètre emprunté. **À vérifier** : si une fixture `compile_pass` autorise
`let a : T[] = param;` sans `own`, c'est une fuite/double-free réelle ; sinon, c'est couvert
en amont et il suffit de corriger le doc.

**Correctif :** (1) réécrire le doc-comment pour décrire la protection réelle ;
(2) ajouter une fixture `compile_fail/ownership/alias_param_array.axle` (ou `compile_pass` si
le borrow est légal et le cleanup volontairement supprimé) pour **figer** le comportement attendu.

---

### Bloc B — Responsabilités & emplacement

#### 🟠 B1 — `current_function()` mal logé + ~6 contournements

**Localisation :** défini dans `hir_codegen/termination.rs:33` ; contourné dans
`alloc/refcount.rs`, `alloc/array_free.rs`, `alloc/stack.rs`, `expr/control.rs`,
`expr/logic.rs`, `aggregates/array/fill.rs`, `builtins/strings.rs`.

**Constat :** il existe un helper propre :

```rust
// termination.rs
pub(in crate::hir_codegen) fn current_function(&self)
    -> Result<FunctionValue<'ctx>, CodegenError> {
    self.mcg.builder.get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))
}
```

10 sites l'utilisent correctement. Mais :

1. **Mauvais foyer.** « Récupérer la `FunctionValue` LLVM courante » n'a **rien** à voir avec
   l'analyse de terminaison. Sa place est `ctx/llvm_helpers.rs` (à côté de `opaque_ptr_type`,
   `undef_of`, `zero_of`) — là où un mainteneur le cherchera. Le ranger dans `termination.rs`
   viole « chaque tâche doit être là où elle est censée être ».
2. **Consolidation incomplète.** ~6 sites réimplémentent à la main
   `get_insert_block().and_then(get_parent)` au lieu d'appeler `current_function()`, avec des
   messages d'erreur et des fallbacks divergents (cf. B2). Le helper existe mais n'est pas
   adopté partout.

**Correctif :** déplacer `current_function()` vers `ctx/llvm_helpers.rs` ; remplacer les ~6
réimplémentations par un appel. (Le watchdog `check_no_*` n'attrape pas ce motif ; un
`grep` de garde `get_insert_block().*get_parent` hors `llvm_helpers.rs` peut être ajouté.)

---

#### 🟡 B2 — Constante d'erreur mal nommée et partagée

**Localisation :** `error/msg/invariants.rs::REFCOUNT_DEC_NO_INSERT_BLOCK`, réutilisée dans
`alloc/array_free.rs::emit_element_walk`.

**Constat :** dans `emit_element_walk` (boucle de cleanup d'éléments de tableau), l'échec
d'extraction de la fonction parente lève `REFCOUNT_DEC_NO_INSERT_BLOCK` — un message qui parle
de **décrément refcount** alors qu'on est dans un **free de tableau**. Diagnostic trompeur si
ça pète. Symptôme direct de la non-adoption de `current_function()` (qui, lui, lève le message
correct `NO_ENCLOSING_FUNCTION`).

**Correctif :** disparaît automatiquement avec B1 (l'appel à `current_function()` porte le bon message).

---

#### 🟡 B3 — `lower_break` ≈ `lower_continue`

**Localisation :** `hir_codegen/stmt/break_continue.rs`.

**Constat :** les deux fonctions sont **identiques** hormis : (a) le message d'erreur
(`BREAK_OUTSIDE_LOOP` vs `CONTINUE_OUTSIDE_LOOP`) et (b) le bloc cible final
(`target.break_block` vs `target.continue_block`). Toute la chaîne intermédiaire (finally →
defers → ffi → cleanups → arena_mark) est copiée-collée — et c'est *cette* copie qui porte
le bug d'ordre A1.

**Correctif :** factoriser en `lower_loop_exit(cg, kind: LoopExitKind)` où
`LoopExitKind ∈ { Break, Continue }` détermine message + bloc cible, et la chaîne passe par
le sous-système unifié de §4.1. Corrige A1 et B3 d'un coup.

---

### Bloc C — Algorithmique / coût compile-time

#### 🟠 C1 — `current_local()` : scan linéaire O(L) dans un chemin chaud

**Localisation :** `hir_codegen/ctx/program_codegen.rs::current_local` ; appelé notamment
dans `hir_codegen/mem/index/gep.rs:120` (lecture de `static_buf_count` pour **chaque** `arr[i]`).

**Preuve :**

```rust
pub(in crate::hir_codegen) fn current_local(&self, id: LocalId)
    -> Option<&'hir HirLocal> {
    let fid = self.state.bindings.current_fn_id?;
    let f = self.hir.functions.get(fid.0 as usize)?;
    f.locals.iter().find(|l| l.id == id)   // ← scan linéaire O(L)
}
```

**Analyse :** `f.locals` est un `Vec<HirLocal>` ; `.find(|l| l.id == id)` est **O(L)** où L =
nombre de locals de la fonction. Or `current_local` est appelé sur le chemin chaud de
l'abaissement des index : pour un noyau numérique avec N expressions `arr[i]` et L locals,
le coût d'abaissement devient **O(N·L)**.

Ce qui rend le constat fort : **c'est le seul lookup linéaire d'une codebase qui est O(1)
partout ailleurs.** `resolve_function` → index direct `mcg.functions[id.0]`. `resolve_method`
→ `TypeIndices.class_defs` (O(1), documenté). `type_def` → `hir.types.get(id.0)`. La doc
`state-carriers.md` vend même `current_local` comme « the `current_fn_id` lookup is the only
indirection » — c'est faux, l'indirection cache un scan. Le motif établi (ids monotones ⇒
indexation dense) n'est pas appliqué ici alors qu'il l'est partout.

**Impact :** dégradation de compile-time non bornée sur les fonctions à beaucoup de locals,
invisible sur les petits cas de test, douloureuse sur le code de prod (gros corps de fonctions).
Pas de bug de correction, mais le projet vise la prod et des temps de compilation prévisibles.

**Correctif (cf. §5.3) :** construire **une fois par fonction** (à l'entrée d'`emit_body`,
quand `current_fn_id` est posé) une table dense `local_index: Vec<u32>` (ou
`DenseMap<usize>`) mappant `LocalId.0 → position dans f.locals`, et faire `current_local`
indexer en O(1). On conserve la source de vérité (lecture du `HirLocal` stampé par sema) ;
on supprime juste le scan. Le watchdog `check_no_state_mirror_in_emit_state` reste satisfait
(on ne mirror **pas** les *faits* `known_nonneg`/`slot_class`/… ; on n'indexe que les
*positions*, ce qui est une optimisation de lookup, pas un miroir d'état sémantique — à
documenter dans le commit pour lever toute ambiguïté avec CONV-004).

---

### Bloc D — Orchestration & invariants

#### 🟠 D1 — `assert_topological` est plus faible que la documentation

**Localisation :** `hir_builder/pipeline/checks_run.rs`.

**Constat :** la doc `sema/pipeline/overview.md` énonce trois invariants d'ordre :

1. `refcount_balance` **après** `ownership` — ✅ encodé : `RefcountBalance::requires() = [Ownership]`.
2. `drop_insertion` **après** `refcount_balance` — ✅ encodé : `DropInsertion::requires() = [RefcountBalance]`.
3. `drop_insertion` **avant** `exception_check` (« pour que les dec/free/dtor fraîchement
   insérés soient comptés dans la propagation d'exceptions ») — ❌ **non encodé**.
   `ExceptionCheck::requires()` renvoie `&[]`.

`assert_topological` ne vérifie que les arêtes `requires` déclarées. L'invariant #3 (et
symétriquement `return_widening` après `return_type` est bien encodé, mais le fait que
`drop_insertion` doive précéder `Flow`/`exception` ne l'est pas) **n'est donc pas protégé** :
réordonner le `registry()` en plaçant `ExceptionCheck` avant `DropInsertion` passerait
l'assert en silence, et produirait un comptage d'exceptions erroné (un `throw` injecté par un
dtor inséré ne serait pas vu par `may_throw`).

**Impact :** l'assertion *donne une fausse confiance*. Elle prétend vérifier l'ordre, mais
laisse passer une réorganisation qui casse un invariant documenté → miscompile silencieux
en prod (les asserts sont `#[cfg(debug_assertions)]`, donc absents en release).

**Correctif :** ajouter les arêtes manquantes pour que l'assert protège **tous** les
invariants documentés :

```rust
impl HirCheck for ExceptionCheck {
    fn requires(&self) -> &'static [CheckId] { &[CheckId::DropInsertion] }
}
// idem si Flow / ReturnType dépendent d'un état produit par les transforms interleaved.
```

C'est un correctif d'une ligne par arête, à coût nul, qui transforme une doc-promesse en
garantie machine. Exactement « nos modifications doivent aider à prévenir/chasser les bugs ».

---

#### 🟡 D2 — `run_all` (analyses) : 17× le couple `pass(); bit=true` vs registry data-driven

**Localisation :** `hir_analyses/mod.rs::run_all`.

**Constat :** le pipeline des **checks** bloquants est *data-driven* (trait `HirCheck`,
`registry(): Vec<Box<dyn HirCheck>>`, exécution + `assert_topological`). Le pipeline des
**analyses** read-only est, lui, une **séquence écrite à la main** où chaque entrée répète :

```rust
may_throw::compute(program);     program.analyses_run.may_throw = true;
tail_call::compute(program);     program.analyses_run.tail_call = true;
purity::run(program);            program.analyses_run.purity = true;
// … 17 fois …
```

Deux problèmes :
1. **Asymétrie architecturale** : deux mécanismes d'orchestration pour deux phases jumelles.
2. **Fragilité** : ajouter une analyse = se souvenir de poser le bit. L'oubli n'est rattrapé
   que par `assert_analyses_ran()` en debug — le bit-flip manuel est précisément le genre de
   ligne qu'on copie-colle en oubliant de la mettre à jour.

**Correctif (cf. §5.4) :** un mini-registre symétrique à `CheckRegistry` : un trait `HirAnalysis`
avec `fn run(&self, &mut HirProgram)` et `fn mark(&self, &mut AnalysesRun)`, un `Vec` ordonné,
une boucle qui appelle `run` **puis** `mark` automatiquement. L'oubli de bit devient
**structurellement impossible** (le `mark` est dans la boucle, pas dans 17 lignes répétées).
Les contraintes d'ordre (p. ex. `alloc_routing` après `uninit_alloc`, déjà respectée par
construction de phase) peuvent être documentées en `requires` comme côté checks.

---

#### 🟡 D3 — État mort : `DiagnosticToggle` / `PipelineConfig::diagnostics`

**Localisation :** `hir_passes/pipeline.rs`.

**Preuve :** `grep -rn "\.diagnostics" axle_sema/src` ne trouve **que** des écritures
(`for_opt_level` → `All`, `for_lsp` → `ErrorsOnly`) et une assertion de test. **Aucun**
transform ni passe ne lit jamais `config.diagnostics`.

**Analyse :** le champ + l'enum `DiagnosticToggle` sont du code mort. Le doc-comment affirme
« LSP / hover paths skip warnings; CLI / build paths emit them » — mais les transforms
(`const_fold`, `peephole`, …) n'émettent pas de diagnostics, donc rien n'est *gaté* par ce
champ. Cela laisse croire à un mécanisme de filtrage des warnings qui **n'existe pas à cet
endroit**, induisant en erreur.

**Correctif :** soit (a) **supprimer** `DiagnosticToggle` + `PipelineConfig::diagnostics`
(et le test associé) si aucune passe n'émet de warning ; soit (b) si un filtrage de warnings
est *prévu*, le câbler réellement (le faire lire par les passes concernées). Vu la consigne
« on consolide l'existant, pas de feature » → **option (a)** : supprimer l'état mort.

---

### Bloc E — Dérives documentaires (corriger pour ne pas induire en erreur)

Ces points ne changent pas le binaire produit, mais une doc fausse coûte cher : elle oriente
les correctifs futurs vers de mauvaises hypothèses. À aligner sur le code.

| # | Fichier | Affirmation du doc | Réalité du code |
|---|---|---|---|
| **E1** | `drop_insertion/mod.rs` | double-free `let a:T[]=b` « non corrigé » | corrigé par `owned_origins`/`collapse_eligible` (cf. A5) |
| **E2** | `emit_state.rs::assert_clean` | « exits with all **four** stacks empty » | en vérifie **cinq** (loop, defer, try_catch, finally, cleanup) |
| **E3** | `sema/pipeline/overview.md` (Phase 4) | liste `inline_trivial → … → slot_class` | le code intercale **`auto_vectorize`** entre `monotonic_break` et `slot_class` |
| **E4** | `overview/pipeline.md` | « An Acquire fence **is emitted** before the destructor/free » | la fence est dans le **runtime** (`refcount.rs:165`), pas émise en IR par codegen |
| **E5** | `unwind_chain.rs` | « **Both** chains now agree » | il y a **trois** chaînes ; break/continue ne s'accorde pas (cf. A1) |

**Correctif :** mise à jour ponctuelle de ces 5 doc-comments/tableaux. E5 se résout
mécaniquement quand A1 est corrigé (il n'y aura *réellement* plus qu'une chaîne).

---

### Bloc F — Simplifications syntaxiques *(faible priorité — et démystification)*

La consigne demandait d'« optimiser les `match {}` inutiles, les assignement-if etc. ».
**Audit honnête :**

> **FAUSSE PISTE #1 — « match booléens ».** Les 12 occurrences de `=> true,` repérées portent
> **toutes** sur des *variants d'enum* (`match kind { Return | Throw => true, … => false }`,
> `match ty { TypeParam(_) => true, … }`). Ce sont des usages **légitimes** de `match` (ou au
> mieux convertibles en `matches!` cosmétiquement). Il n'y a **pas** de `match x { true => …,
> false => … }` à 2 bras à éliminer. Je ne fabrique pas de constat ici.

> **FAUSSE PISTE #2 — auto-vectorisation de la division.** Suspectée comme un possible
> changement de sémantique d'exception à -O0. Vérification faite : `auto_vectorize/emit.rs:68`
> **exclut explicitement** `Div` (commentaire : *« no per-lane guard — vectorising a division
> would silently [changer la sémantique] »*). C'est une décision **correcte et documentée**,
> pas un bug. La division scalaire entière est gardée (`ops/arith.rs:261-279`, guard
> `r==0 || overflow` → throw), et la vectorisation ne touche pas à ce chemin. ✅

**Vrais gains de simplification** (déjà couverts par les correctifs structurels) :
- Les helpers `emit_string_free` (A4), `emit_refcount_release` (A3), `current_function`
  généralisé (B1) **suppriment** mécaniquement la majorité du copier-coller.
- `emit_owned_ffi_string_frees()` ⇒ délégation à `…_above_depth(0)` (A4).
- `flush_pending_defers()` ⇒ délégation à `…_above_depth(0)` **uniquement si** la sémantique
  est identique. **Attention** : `flush_pending_defers()` ne draine que la *frame courante*
  (s'arrête à la première frame vide), alors qu'il n'existe **qu'une seule** frame de defer
  par fonction (`emit_body.rs:112` push unique). Les deux sont donc équivalents *en pratique*,
  mais la dépendance à « une seule frame » est implicite et fragile → **documenter** ou
  unifier via le sous-système §4.1 plutôt que par une délégation aveugle.


---

## 4. Architecture corrigée (schémas ASCII)

> **Légende commune à tous les schémas**
> ```
>   ┌──────┐   module / fichier            ──▶   appel direct (« utilise »)
>   │ Box  │   ou sous-système             ┄┄▶   relation de données (lit / stampe)
>   └──────┘                                ⟂    transform mutant interleavé
>   «trait»    contrat partagé (trait)      cg.…   carrier d'état (self.…)
>   [O(1)]     complexité visée             🔴/🟠 sévérité du défaut corrigé ici
> ```

### 4.1 Sous-système unifié de cleanup / unwind  *(corrige A1·A2·A3·A4·B3·E5)*

**Problème actuel** — trois chaînes divergentes + quatre piles à logique quadruplée :

```
   AVANT (éclaté, incohérent)
   ───────────────────────────────────────────────────────────────────
   exit.rs (return/tail) ─┐
   unwind_chain.rs (throw)─┼─▶ defers ▶ MUTEX ▶ ffi ▶ arena      (ordre #1)
                           │
   break_continue.rs ──────┴─▶ defers ▶ ffi ▶ MUTEX ▶ arena_mark (ordre #2) 🔴 A1
                                        └─────┬─────┘
                                     inversion silencieuse

   4 piles + 4× {current_X_depth(), flush_X_above_depth()}  🟠 A2
   chaque site ré-épelle l'ordre à la main → A1 est la preuve qu'on s'y trompe
```

**Cible** — *une* façade ordonnée, *un* registre de ressources, *zéro* ordre ré-épelé :

```
   APRÈS (unifié)
   ═══════════════════════════════════════════════════════════════════════════

                     ┌───────────────────────────────────────────┐
   return / tail ───▶│                                           │
   throw         ───▶│   ScopeUnwind  (✦ nouveau sous-système)    │
   break/continue ──▶│   hir_codegen/ctx/unwind/                  │
                     │                                           │
                     │   pub fn run_exit(cg, ExitKind, Bound)     │
                     │     │                                     │
                     │     ▼  ordre CANONIQUE unique (LIFO)       │
                     │   ┌─────────────────────────────────────┐ │
                     │   │ 1. finally   (emit_finally_blocks)   │ │
                     │   │ 2. defer     (flush_defers)          │ │
                     │   │ 3. mutex     (emit_mutex_unlocks)    │ │  ← ordre figé,
                     │   │ 4. ffi_str   (emit_ffi_string_frees) │ │    UN SEUL endroit
                     │   │ 5. arena     (reset | reset_to_mark) │ │
                     │   └─────────────────────────────────────┘ │
                     └───────────────────────────────────────────┘
                                       │
                  itère sur un registre ordonné de ressources
                                       ▼
        ┌────────────────────────────────────────────────────────────┐
        │ «trait» ScopedUnwind                                          │
        │   fn pending_depth(&self, st: &ScopeStacks) -> usize          │
        │   fn emit_above(&self, cg, floor) -> Result<(),CodegenError>   │
        │   fn order(&self) -> UnwindRank   // 1=finally … 5=arena       │
        └────────────────────────────────────────────────────────────┘
            ▲            ▲              ▲              ▲           ▲
         Finally      Defers      MutexUnlocks   FfiStrings    Arena
         (rank 1)     (rank 2)     (rank 3)       (rank 4)    (rank 5)
            │            │              │              │           │
            └── chacun lit SA pile sur cg.state.scopes (✦ inchangé) ──┘

   Bound = quelle portion vider :
     • ExitKind::Function      → Bound::All           (floor = 0 partout)
     • ExitKind::Loop{snap}    → Bound::AboveSnapshot (floors = snap.*)
```

**Ce que ça supprime / verrouille :**

- **A1/E5** : l'ordre 1→5 n'existe plus qu'**une fois** (dans `run_exit`). `return`, `throw`,
  `break`, `continue` ne peuvent plus diverger — ils passent tous par la même façade. La
  prétention « both chains agree » devient **vraie par construction**.
- **A2** : ajouter une ressource = implémenter `ScopedUnwind` + lui donner un `UnwindRank`.
  Les sites de sortie ne changent **pas** (ils itèrent le registre). L'oubli d'un site
  devient impossible.
- **B3** : `lower_break`/`lower_continue` deviennent deux lignes (`run_exit(cg, Loop, …)` +
  `branch` vers le bon bloc).
- **A4** : `emit_ffi_string_frees` (la ressource FFI) est l'unique implémentation ; `lower_string_free`
  (statement explicite) appelle le même helper bas niveau `emit_string_free(cg, ptr)`.

> **Snapshot de boucle.** `LoopContext` garde déjà `{cleanup_depth, defer_depth,
> ffi_string_depth, finally_depth, arena_mark}`. On le renomme `LoopUnwindSnapshot` et il
> devient l'argument `Bound::AboveSnapshot`. Aucune donnée nouvelle, juste un regroupement
> nommé — « certaines notions méritent une class » appliqué ici.

### 4.2 Drop refcount : une seule source de vérité  *(corrige A3)*

```
   AVANT                                   APRÈS
   ─────────────────────                   ──────────────────────────────────────
   refcount.rs                             alloc/refcount_release.rs  (✦ partagé)
     emit_dec_with_drop ─┐                   pub fn emit_refcount_release(
   array_free.rs         ├─ MÊME motif         cg, ptr, drop: DropAction)
     emit_refcount_dec_  ┘  copié 🔴 A3            │
       slot                                       ▼  motif UNIQUE :
                                            dec ▶ icmp eq 1 ▶ br ▶ [drop] ▶ free ▶ end
                                                              └ DropAction ─┘
   2 copies du motif drop                  enum DropAction {
   → divergence = double-free/fuite          SharedFreeOnly,                  // slot Shared<T>
                                             DtorThenSharedFree(TypeId),      // RefcountDec local
                                           }
        refcount::refcount_dec     ─▶ emit_refcount_release(.., DtorThenSharedFree?|SharedFreeOnly)
        array_free::*_dec_slot     ─▶ emit_refcount_release(.., SharedFreeOnly)
```

Un seul endroit encode « `==1` ⇒ dernier propriétaire ⇒ drop ». Un correctif futur de l'ABI
de décrément touche **une** fonction.

### 4.3 Symétrie checks ⇄ analyses  *(corrige D2 ; renforce D1)*

```
   hir_builder/pipeline/checks_run.rs        hir_analyses/registry.rs (✦ nouveau, miroir)
   ──────────────────────────────────        ─────────────────────────────────────────────
   «trait» HirCheck                          «trait» HirAnalysis
     id() · run() · requires() · should_run    id() · run() · marks(&mut AnalysesRun)
   registry(): Vec<Box<dyn HirCheck>>        registry(): Vec<Box<dyn HirAnalysis>>
   run_blocking_checks():                    run_all():
     assert_topological(®)   ← #[cfg(dbg)]     assert_topological(®)   ← #[cfg(dbg)]
     for c in ®: if should_run { c.run }       for a in ®: a.run(p); a.marks(&mut p.analyses_run)
                                                                      └──────── auto, plus de
                                                                                17× bit-flip 🟡 D2
   D1 : ajouter les `requires` manquants      (mêmes `requires` pour figer l'ordre des analyses
        (ExceptionCheck → DropInsertion …)     dépendantes : alloc_routing → uninit_alloc, …)
```

Les deux phases jumelles partagent enfin **le même squelette d'orchestration**. Le bit
`analyses_run.X` est positionné dans la boucle, pas dans une ligne copiée → oubli impossible.

### 4.4 Réorganisation de l'arborescence  *(applique « thématique-action » + bons foyers)*

Réorganisation **ciblée** (la structure actuelle est déjà bonne ; on corrige les foyers
fautifs et on regroupe le cleanup) :

```
   axle_codegen/src/hir_codegen/ctx/
   ├── llvm_helpers.rs        ← ✦ ACCUEILLE current_function()  (déplacé depuis termination.rs, B1)
   ├── unwind/                ← ✦ NOUVEAU dossier (regroupe l'éclaté cleanup_chain.rs, A2)
   │   ├── mod.rs             ·   façade run_exit() + ExitKind/Bound + UnwindRank
   │   ├── scoped.rs          ·   «trait» ScopedUnwind
   │   ├── finally.rs         ·   impl Finally   (ex emit_finallies_above_depth)
   │   ├── defers.rs          ·   impl Defers    (ex flush_pending_defers*)
   │   ├── mutex.rs           ·   impl MutexUnlocks (ex emit_cleanups_above_depth)
   │   ├── ffi_strings.rs     ·   impl FfiStrings + emit_string_free (A4, partagé avec dispatcher)
   │   └── arena.rs           ·   impl Arena (reset | reset_to_mark)
   └── (cleanup_chain.rs SUPPRIMÉ — son contenu réparti ci-dessus)

   axle_codegen/src/hir_codegen/alloc/
   ├── refcount.rs            ← appelle refcount_release
   ├── refcount_release.rs    ← ✦ NOUVEAU : motif drop unique (A3)
   └── array_free.rs          ← appelle refcount_release + emit_element_walk inchangé

   axle_sema/src/hir_analyses/
   ├── mod.rs                 ← ne contient plus la séquence à la main
   └── registry.rs            ← ✦ NOUVEAU : HirAnalysis + registry() + run_all() (D2)
```

**Règles respectées :** chaque fichier < 450 lignes (les `unwind/*.rs` sont de petits modules
mono-responsabilité) ; nommage `thématique-action` (`unwind/{finally,defers,mutex,…}`) ;
ranger en sous-dossiers plutôt qu'en vrac (`ctx/unwind/`) ; chaque tâche à son foyer
(`current_function` → `llvm_helpers`).


---

## 5. Plan algorithmique complet (arbre d'appel sémantique)

> Objectif : noms de fonctions sémantiquement explicites, **chaque cas traité**, aucun
> recoin laissé à l'imprévu. Les signatures sont en Rust idiomatique du dépôt
> (`Result<_, CodegenError>`, `pub(in crate::hir_codegen)`). Tout passe les watchdogs
> existants (dispatchers exhaustifs, pas de `unwrap`/`panic`, etc.).

### 5.1 Sous-système `ScopeUnwind` — arbre d'appel

```
run_exit(cg, kind: ExitKind, bound: Bound)                         [façade unique]
│   // kind  ∈ { Function, Loop }            → choisit le terminateur en fin
│   // bound ∈ { All, AboveSnapshot(LoopUnwindSnapshot) } → floors par ressource
│
├─ if cg.current_block_is_terminated() { return Ok(()) }           [garde idempotente]
│
├─ for resource in UNWIND_REGISTRY (trié par UnwindRank 1→5):       [ordre CANONIQUE unique]
│   │   // UNWIND_REGISTRY: &[&dyn ScopedUnwind] = [Finally, Defers, MutexUnlocks,
│   │   //                                          FfiStrings, Arena]
│   │
│   ├─ let floor = bound.floor_for(resource.order(), &cg.state.scopes);
│   │     // All            → 0
│   │     // AboveSnapshot  → snapshot.depth_for(resource.order())
│   │
│   ├─ resource.emit_above(cg, floor)? ──────────────────────────▶ (dispatch par ressource)
│   │     │
│   │     ├─ Finally::emit_above       → emit_finally_blocks_above(cg, floor)
│   │     │     └─ détache finally_stack[floor..], LIFO, lower_block, ré-attache
│   │     │         (gère « finally qui sort abruptement supplante le transfert »)
│   │     ├─ Defers::emit_above        → flush_defers_above(cg, floor)
│   │     │     └─ pop LIFO sur defer_stack jusqu'à floor ; restaure sur erreur
│   │     ├─ MutexUnlocks::emit_above  → emit_mutex_unlocks_above(cg, floor)
│   │     │     └─ pour chaque Cleanup::MutexUnlock(ptr) au-dessus de floor : runtime unlock
│   │     ├─ FfiStrings::emit_above    → emit_ffi_string_frees_above(cg, floor)
│   │     │     └─ pour chaque alloca au-dessus de floor : emit_string_free(cg, ptr)  ◀─┐
│   │     └─ Arena::emit_above         → emit_arena_release(cg, bound)                  │
│   │           ├─ Bound::All           → emit_arena_reset_if_used(cg)                  │
│   │           └─ Bound::AboveSnapshot → if let Some(mark)=snap.arena_mark {           │
│   │                                        emit_arena_reset_to_mark(cg, mark) }       │
│   │                                                                                   │
│   └─ if cg.current_block_is_terminated() { break }  // un defer/finally a terminé     │
│                                                                                       │
├─ if cg.current_block_is_terminated() { return Ok(()) }   // re-check post-émission    │
│                                                                                       │
└─ match kind {                                            // terminateur, UN endroit   │
     ExitKind::Function => emit_function_terminator(cg, reason)  // ret v / ret void /  │
     │                       // zero_for_promoted_return pour `return;` vs slot non-Unit│
     ExitKind::Loop(tgt) => cg.mcg.builder.build_unconditional_branch(tgt)?  // br bloc │
   }                                                                                    │
                                                                                        │
   emit_string_free(cg, ptr) ◀────────────────────────────────────────────────────────┘
     └─ RuntimeCall::new(cg, abi::symbol::STRING_FREE, Void).arg_ptr(ptr).build(LL_…)  [A4 : 1 impl]
```

**Cas traités exhaustivement (aucun imprévu) :**

| Cas source | Chemin | Garantie |
|---|---|---|
| `return v;` / tail-expr | `run_exit(Function, All)` + terminateur valeur | finally→defers→mutex→ffi→arena, puis `ret` |
| `return;` dans `void main` promu `i32` | idem, `zero_for_promoted_return` | `ret i32 0` |
| `throw e;` (avec try-scope) | branche dispatch **avant** `run_exit` (inchangé) | unwind borné au try-body |
| `throw e;` (sans try-scope) | `run_exit(Function, All)` + propagate/abort | même ordre que `return` |
| `break;` / `continue;` | `run_exit(Loop(target), AboveSnapshot(snap))` | ne vide que l'intra-boucle |
| `finally { return; }` | `current_block_is_terminated()` après chaque ressource | supplante le transfert en cours |
| bloc qui *fall-through* | `drop_insertion` (Mécanisme 1) place les dec en fin de bloc | indépendant de `run_exit` |
| bloc terminé (dead code après terminateur) | garde idempotente d'entrée | aucun double-terminateur |

**Signatures cibles :**

```rust
// ctx/unwind/mod.rs
pub(in crate::hir_codegen) enum ExitKind<'ctx> {
    Function(ExitReason<'ctx>),         // réutilise l'enum exit.rs existant
    Loop(inkwell::basic_block::BasicBlock<'ctx>),
}
pub(in crate::hir_codegen) enum Bound { All, AboveSnapshot(LoopUnwindSnapshot) }

pub(in crate::hir_codegen) fn run_exit<'ctx,'hir>(
    cg: &mut ProgramCodegen<'ctx,'hir>, kind: ExitKind<'ctx>, bound: Bound,
) -> Result<(), CodegenError>;

// ctx/unwind/scoped.rs
pub(in crate::hir_codegen) trait ScopedUnwind {
    fn order(&self) -> UnwindRank;                              // 1..=5
    fn pending_depth(&self, st: &ScopeStacks<'_>) -> usize;     // pour les asserts/diag
    fn emit_above<'ctx,'hir>(&self, cg: &mut ProgramCodegen<'ctx,'hir>, floor: usize)
        -> Result<(), CodegenError>;
}
```

### 5.2 `emit_refcount_release` — arbre d'appel  *(A3)*

```
emit_refcount_release(cg, ptr: PointerValue, drop: DropAction)
│
├─ let prev = RuntimeCall(REFCOUNT_DECREMENT, i32).arg_ptr(ptr).build()?  // ancien compteur
├─ let f    = cg.current_function()?                                       // B1 (foyer correct)
├─ let (drop_bb, end_bb) = (append_bb(f, DROP_BB), append_bb(f, END_BB))
├─ build_int_compare(EQ, prev, 1)  →  build_conditional_branch(.., drop_bb, end_bb)
│
├─ position_at_end(drop_bb)
│   └─ match drop {                                                        // exhaustif
│        DropAction::SharedFreeOnly            => { /* rien */ }
│        DropAction::DtorThenSharedFree(class) =>
│            if let Some(dtor)=cg.indices.destructors.get(&class) {
│                build_call(resolve_function(dtor), [ptr]) }               // dtor avant free
│      }
│   └─ RuntimeCall(SHARED_FREE, Void).arg_ptr(ptr).build()?                // free
│   └─ build_unconditional_branch(end_bb)
│
└─ position_at_end(end_bb)

Appelants :
  refcount::refcount_dec(cg, class_id, inner)
    → emit_refcount_release(cg, ptr, class_id.map_or(SharedFreeOnly, DtorThenSharedFree))
  array_free::emit_refcount_dec_slot(cg, slot)
    → emit_refcount_release(cg, slot, SharedFreeOnly)
```

### 5.3 `current_local` en O(1)  *(C1)*

```
emit_body(cg, i, f):                                  [entrée de la passe 3]
│   ├─ cg.state.bindings.current_fn_id = Some(FunctionId(i))
│   └─ build_local_index(cg, f)            ✦ NOUVEAU, O(L) une seule fois
│         └─ pour (pos, l) in f.locals.enumerate():
│               cg.state.bindings.local_index.insert(l.id.0, pos)   // DenseMap<usize>

current_local(cg, id) -> Option<&HirLocal>            [chemin chaud, désormais O(1)]
│   ├─ let fid = cg.state.bindings.current_fn_id?
│   ├─ let f   = cg.hir.functions.get(fid.0 as usize)?
│   ├─ let pos = *cg.state.bindings.local_index.get(&id.0)?         // O(1)
│   └─ f.locals.get(pos)                                            // O(1), source de vérité
```

> **Conformité CONV-004.** On n'indexe que des **positions** (`LocalId → usize`), pas des
> *faits sémantiques* (`known_nonneg`/`slot_class`/`owns_ffi_string`/`static_buf_count`),
> qui restent lus directement sur le `HirLocal`. Le watchdog `check_no_state_mirror_in_emit_state`
> cible nommément ces 4 faits — l'index de position n'en fait pas partie. À expliciter dans
> le message de commit pour éviter tout faux positif de relecture.

### 5.4 `AnalysisRegistry` — arbre d'appel  *(D2)*

```
run_all(program):
│   ├─ let reg = registry()                  // Vec<Box<dyn HirAnalysis>>, ordre figé
│   ├─ #[cfg(debug_assertions)] assert_topological(®)   // mêmes `requires` que les checks
│   └─ for a in ®:
│         a.run(program);                     // exécute l'analyse
│         a.marks(&mut program.analyses_run); // pose LE bit — automatique, plus de 17× copie

«trait» HirAnalysis {
    fn id(&self) -> AnalysisId;
    fn run(&self, p: &mut HirProgram);
    fn marks(&self, ar: &mut AnalysesRun);    // ex: ar.may_throw = true
    fn requires(&self) -> &'static [AnalysisId] { &[] }   // ex: AllocRouting ⇐ UninitAlloc
}
```

**Cas traités :** chaque analyse existante (`may_throw`, `tail_call`, `purity`, `termination`,
`arena_usage`, `ffi_string_ownership`, `ctor_init`, `loop_shape`, `alloc_routing`,
`loop_arena_scope`, `loop_unroll`, `index_signedness`, `main_signature`, `param_abi_attrs`,
`load_abi_attrs`, `inline_decision`, `subclass_closure`) devient un petit `struct` + `impl
HirAnalysis`. `assert_analyses_ran()` reste le filet debug, mais l'oubli de bit ne peut plus
naître (le `marks` est dans la boucle).


---

## 6. Plan d'exécution sans régression

### 6.1 Ordonnancement des correctifs (du plus sûr au plus structurant)

Chaque étape est indépendamment livrable et testable ; l'ordre minimise le risque et fait
en sorte que chaque étape bénéficie des helpers introduits par la précédente.

```
 Étape 0  ─ Documentation only (E1-E5, A5#1) ............ risque nul, débloque la lecture
 │         · réécrire le doc-comment « Aliasing trap » de drop_insertion/mod.rs
 │         · corriger « four stacks » → « five » dans assert_clean
 │         · ajouter auto_vectorize au schéma Phase 4 ; préciser fence « runtime »
 │         · retirer la prétention « both chains agree » (sera vraie après Étape 3)
 │
 Étape 1  ─ Helpers bas niveau, zéro changement de comportement ......... 🟡
 │         · déplacer current_function() → ctx/llvm_helpers.rs (B1) ; rallier les ~6 sites
 │         · introduire emit_string_free() ; les 3 sites FFI l'appellent (A4)
 │         · supprimer DiagnosticToggle/PipelineConfig::diagnostics (D3)
 │         ⇒ IR identique → tous les compile_pass/compile_fail inchangés
 │
 Étape 2  ─ Refcount release unifié (A3) ................................ 🔴 (mais IR identique)
 │         · créer alloc/refcount_release.rs (motif extrait tel quel)
 │         · refcount.rs & array_free.rs délèguent
 │         ⇒ golden-test IR : l'IR émis doit être bit-à-bit identique (refactor pur)
 │
 Étape 3  ─ Sous-système ScopeUnwind (A1·A2·B3·E5) ..................... 🔴 changement réel
 │         · créer ctx/unwind/ ; migrer finally/defers/mutex/ffi/arena en impls ScopedUnwind
 │         · run_exit() ; exit.rs, unwind_chain.rs, break_continue.rs y délèguent
 │         ⚠ SEUL changement de comportement : break/continue passent de (ffi→mutex) à
 │           (mutex→ffi). C'est précisément la correction d'A1.
 │         ⇒ ajouter une fixture compile_pass ciblée (voir 6.2) qui exerce
 │           `synchronized(m){ let s=ffiString(); if c { break; } }` et fige l'ordre
 │
 Étape 4  ─ Invariants & symétrie (D1·D2) .............................. 🟠
 │         · ajouter les arêtes requires manquantes (ExceptionCheck⇐DropInsertion, …) (D1)
 │         · AnalysisRegistry (D2) — refactor pur, l'ordre d'exécution est préservé
 │         ⇒ assert_topological en debug ; ordre des analyses inchangé → IR identique
 │
 Étape 5  ─ Perf compile-time (C1) ..................................... 🟠
 │         · build_local_index() + current_local() O(1)
 │         ⇒ IR identique, seul le temps de compilation baisse ; vérifier via axle_bench
 │
 Étape 6  ─ Edge ownership (A5#2) ...................................... 🔴 [à valider en build]
           · déterminer le statut de `let a:T[] = param;` (rejeté par ownership ? ou libéré ?)
           · figer par fixture compile_fail/ownership/ OU compile_pass/ selon la décision
```

### 6.2 Préservation des tests (contrainte explicite)

Le harnais (`tests/samples.rs`) discrimine par **chemin** :
`compile_pass/*` doit réussir, `compile_fail/*` doit `is_failed`, `pending_features/*` est
skippé, codegen ne teste que `compile_pass`. Règles de non-régression :

1. **Aucune fixture existante n'est modifiée ni déplacée.** Les 351 `compile_pass` doivent
   rester verts, les 127 `compile_fail` rouges avec le **même code d'erreur** (l'ordre des
   diagnostics est stable via `sort_errors` par `(span.start, code)` — inchangé).
2. **Refactors purs (Étapes 1, 2, 4, 5)** : ajouter un *golden test* d'IR sur 2-3 noyaux
   représentatifs (un `Shared<T>` qui drop, un `T[]` qui free, un `synchronized`+`return`)
   et exiger une IR **identique** avant/après. C'est le filet qui prouve « refactor, pas
   changement ».
3. **Changement réel (Étape 3)** : une nouvelle fixture `compile_pass/exceptions/
   unwind_order_break.axle` exerçant un `break` hors d'un `synchronized` détenant une string
   FFI, plus une assertion d'IR figeant l'ordre `mutex→ffi`. Elle **documente** la correction
   d'A1 et empêche toute régression future de l'ordre.
4. **Nouveaux watchdogs** (verrouillent les correctifs) :
   - `check_single_unwind_chain.sh` : interdit tout appel direct à `emit_mutex_unlocks_above` /
     `flush_defers_above` / `emit_ffi_string_frees_above` **hors** de `ctx/unwind/` (force le
     passage par `run_exit`, empêche la réapparition d'une 2ᵉ chaîne — verrou anti-A1).
   - `check_no_inline_current_function.sh` : interdit `get_insert_block().*get_parent` hors
     `ctx/llvm_helpers.rs` (verrou anti-régression B1).
   - `check_refcount_release_single.sh` : interdit le motif `icmp eq …, 1` + `SHARED_FREE`
     hors `alloc/refcount_release.rs` (verrou anti-A3).

### 6.3 Risques résiduels & points à valider en build

| Point | Pourquoi non tranché en statique | Action de validation |
|---|---|---|
| A5#2 (`let a:T[]=param`) | dépend du verdict du checker d'ownership, non rejouable sans build | écrire la fixture, observer `is_failed` ; trancher doc vs cleanup |
| Golden IR Étapes 1/2/4/5 | l'égalité bit-à-bit ne se prouve qu'en émettant | `cargo test` + diff IR sur les 3 noyaux |
| Étape 3 (ordre break/continue) | l'IR cible se vérifie à l'émission | fixture + assertion d'ordre |
| `build_local_index` & CONV-004 | le watchdog pourrait mal classer l'index | exécuter `check_no_state_mirror_in_emit_state.sh` après l'Étape 5 |

---

## 7. Conclusion

`axle_sema` / `axle_codegen` est une base **mûre et disciplinée** : watchdogs verts,
erreurs et symboles centralisés, dispatchers exhaustifs, modèle mémoire (refcount/fence)
correct là où il a été vérifié. Il n'y a **pas** de désordre de fond à reprendre.

Les gains de cette consolidation sont concentrés et à fort effet de levier :

- **Un seul** chemin de cleanup ordonné (au lieu de trois divergents) → supprime un risque
  mémoire latent (A1) et rend l'ajout de ressources sûr (A2).
- **Une seule** source de vérité pour le drop refcount (A3) → plus de divergence
  double-free/fuite possible sur correctif.
- Les invariants documentés deviennent **vérifiés par la machine** (D1) plutôt que promis
  en prose, et l'orchestration des analyses devient **symétrique** et infaillible au bit-flip
  (D2).
- Le seul point chaud algorithmique non-O(1) est ramené à O(1) (C1).
- Les helpers introduits **absorbent** mécaniquement la quasi-totalité du copier-coller
  (A4, B1, B3) — la simplification syntaxique demandée tombe en sous-produit, sans toucher
  aux `match` légitimes (cf. les fausses pistes §F).

Tout cela **sans aucune feature nouvelle**, en préservant l'intégralité des tests
(`compile_pass`/`compile_fail`), et en ajoutant des watchdogs qui **figent** chaque
correction pour qu'elle ne régresse pas. L'objectif « prévenir/chasser plus facilement les
bugs » et « aucune merde mémoire/pointeur » est servi directement par l'unification du
cleanup et du drop refcount, qui étaient les deux seuls endroits où une divergence silencieuse
pouvait, à terme, produire un double-free ou une fuite.

> Rappel d'intégrité : ce rapport repose sur de l'**analyse statique** (build indisponible).
> Les rares points marqués `[à valider en build]` doivent être confirmés par `cargo test` +
> les watchdogs côté dépôt avant merge.
