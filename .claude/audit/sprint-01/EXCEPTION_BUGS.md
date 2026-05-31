# Audit de consolidation — `axle_sema` & `axle_codegen`

> **Nature** : audit de correction (bug hunting), d'architecture et de responsabilités. **Aucune feature ajoutée** — uniquement consolidation de l'existant.
> **Périmètre figé** : on conserve tous les tests unitaires, tous les programmes Axle qui doivent compiler, et tous les fixtures `compile_fail` attendus en `result.is_failed`.
> **Mode** : analyse statique exhaustive (lecture du code, greps ciblés, exécution des watchdogs CI bash du dépôt, raisonnement algorithmique). La toolchain Rust + LLVM 18 n'étant pas disponible dans l'environnement d'audit, les bugs de codegen sont prouvés par lecture de l'IR émise et reproduction symbolique, pas par exécution.

---

## 0. Résumé exécutif

État général : **codebase mature, disciplinée, exceptionnellement bien documentée**. Les 23 watchdogs CI passent tous (`check_layers`, `check_no_unwrap`, `check_no_panic_family`, `check_file_lengths`, …) ; les violations *grep-ables* sont déjà couvertes. Les défauts restants sont donc des **bugs de logique / d'algorithme / de workflow** que le grep ne peut pas voir, et des **dettes d'architecture** que le projet documente déjà partiellement dans `.claude/roadmap/remaining.md`.

### Table des findings

| Id | Sévérité | Domaine | Titre | Statut vs roadmap |
|----|----------|---------|-------|-------------------|
| **F1** | 🔴 **S1 — miscompile** | codegen / DSE | `x OP= …` et `x++` effacent le store d'init → lecture mémoire non initialisée | Connu mais **mal caractérisé** |
| **F2** | 🟠 **S2 — mémoire/héritage** | sema+codegen | Le modèle de destructeurs **ne compose pas avec l'héritage** | Partiel (gaté field-inheritance) |
| **F3** | 🟡 **S3 — fuite mémoire** | sema / drop | `return a.length;` (a : `T[]`) **fuit** le buffer | **Nouveau** |
| **F4** | 🟠 **S2 — landmine** | sema / flow | `reachable_return` classe `TryResources` « ne termine jamais » → futur faux `E0001` | **Nouveau** (oubli) |
| **F5** | 🟡 **S3 — robustesse** | codegen / unwind | `emit_unwind_terminator` renvoie `undef` pour `ScalableVectorType` (dép. ARM SVE non gardée) | Partiel |
| **A1** | 🟠 **S2 — architecture** | codegen | **9 caches manuels** (mem2reg/GVN/DSE « à la main ») — cause-racine de F1 | Implicite |
| **A2** | 🟡 **S3 — contrat** | codegen | `tbaa`/`nonnull_md`/`branch_weights`/`range_md` dérivent des faits par `match HirType` | Connu (§6.2) |
| **A3** | ⚪ **S4 — dette** | hir | `HirProgram.devirtualize` : champ déclaré, **aucun producteur ni consommateur** | **Nouveau** |
| **A4** | ⚪ **S4 — dette** | hir | `HirStmtKind::Unset` : variante dépréciée encore présente (PROP-019) | Connu |
| **T1** | 🟠 **S2 — couverture** | tests | Tests codegen vérifient la *bonne-formation* (`m.verify()`), pas la *valeur* → F1 passe au travers | **Nouveau** |
| **T2** | 🟡 **S3 — couverture** | tests | Aucun fixture exception × cleanup × héritage de bout en bout | Connu (§16) |

Détails en §7 (architecture corrigée) et §8 (plan algorithmique). Plan d'exécution priorisé en §9.

---

## 1. Méthodologie & périmètre

### 1.1 Ce qui a été lu

- **Docs** : `CLAUDE.md`, `.claude/rules/CONVENTIONS.md` (36 CONV), `.claude/roadmap/remaining.md`, `.claude/docs/{overview,sema,codegen,memory}/…`.
- **`axle_sema`** (228 fichiers, ~40 700 LoC) : `hir_builder/pipeline/{orchestrate,checks_run}.rs`, `hir_builder/stmt/exceptions.rs`, `ctx/lower_ctx.rs`, `hir_analyses/{may_throw,subclass_closure}.rs`, `hir_checks/flow/reachable_return.rs`, `hir_passes/drop_insertion/*`, `hir_builder/synth_dtor.rs`, `assignability/mod.rs`.
- **`axle_codegen`** (172 fichiers, ~25 800 LoC) : `hir_codegen/assignment/{assign,inc_dec,lvalue,mod}.rs`, `hir_codegen/ctx/{cache_api,emit_state,llvm_helpers}.rs`, `hir_codegen/exceptions/*`, `hir_codegen/{stmt/dispatcher,alloc/refcount,alloc/array_free}.rs`, `hir_codegen/optimization/metadata/*`, `compiler.rs`, `hir_codegen/ctx/program_codegen.rs`.

### 1.2 Contrat fondateur (rappel)

> **« sema décide, codegen transcrit. »** Toute décision de forme se matérialise en **champ estampillé sur le HIR** par une passe `axle_sema`. Codegen **lit** — il ne re-dérive jamais.

C'est l'invariant de référence pour juger A1/A2 : chaque endroit où codegen *décide* au lieu de *lire* est un canal de divergence silencieuse.

---

## 2. Bugs de correction

> Chaque fiche : **symptôme → reproduction → cause-racine → correctif → test manquant**. Tous les correctifs respectent le contrat, sans feature.

### 🔴 F1 — `x OP= …` / `x++` effacent le store d'initialisation (MISCOMPILE)

**Sévérité : S1 (corruption silencieuse — le binaire calcule faux sans diagnostic).**

#### Symptôme

Pour une affectation composée (`+=`,`-=`,`*=`,`/=`,`%=`,`&=`,`|=`,`^=`,`<<=`,`>>=`) **ou** un `++`/`--` sur une locale *fraîchement initialisée dans le même bloc de base*, codegen **efface le store d'initialisation** comme s'il était mort. Le `load` lit alors de la mémoire non initialisée.

```axle
fn main() : i32 {
    let mut x : f64 = 9.0;
    x /= three();          // <- le `store 9.0` est supprimé
    if (x != 3.0) { return 2; }
    return 0;
}                          // observé : exit code 2
```

#### Périmètre réel (plus large que la roadmap)

La roadmap limite le bug au cas « RHS = appel inliné en constante ». **Inexact.** La condition réelle :

> *Aucun événement d'invalidation de cache (appel, changement de bloc, `&local`, écriture-buffer) ne survient entre le store d'init et le store composé.*

Donc **avec un RHS purement littéral, le bug se produit aussi** :

```axle
fn f() : i32 { let mut x : i32 = 1; x += 2;  return x; }   // faux
fn g() : i32 { let mut i : i32 = 0; i++;     return i; }   // faux (inc_dec)
```

Pourquoi `x = x / three()` (assign) fonctionne, lui :

| Forme | Lecture de `x` via | Conséquence de l'effacement du store d'init |
|-------|--------------------|---------------------------------------------|
| `x = x / 3.0` (assign) | `load_local` → **hit cache** → constante `9.0` *propagée* | inoffensif : rien ne relit le slot |
| `x /= 3.0` (compound) | `typed_load` → **vrai `load`** émis | **fatal** : `%v = load x` lit de l'`undef` |

Le cas « call inliné » n'est qu'un déclencheur : il supprime juste l'appel qui *par accident* nettoyait le tracker de stores en attente.

#### Cause-racine (prouvée par lecture du code)

Codegen implémente une DSE « maison » à l'émission IR :

- `BlockCaches.pending_local_stores : HashMap<u32, InstructionValue>` (`ctx/emit_state.rs`).
- `record_pending_local_store(id, new)` (`ctx/cache_api.rs`) : insère `new` et **`erase_from_basic_block()` le store précédent** s'il existe, en *supposant* qu'aucun lecteur n'est passé.
- Invariant de sûreté : **tout *read* du slot doit appeler `drop_pending_local_store(id)`**.

Cet invariant n'est honoré **que** dans `load_local` (`expr/leaves/locals.rs`) :

```rust
let value = builder.build_load(...)?;
cg.record_local_load(id, value);
cg.drop_pending_local_store(id);   // <- l'invariant
```

Or `compound` (`assignment/assign.rs`) lit via **`typed_load`**, et `inc_dec` via **`build_load` direct** — aucun n'appelle `drop_pending_local_store`. `typed_load` (`ctx/llvm_helpers.rs`) prend un `ptr` brut, ne connaît pas le `LocalId`, ne touche jamais le tracker. Le store d'init reste « en attente », puis `track_pending_store_for_dse → record_pending_local_store` croit qu'il est mort et l'efface.

#### Correctif (minimal, sûr, sans régression DSE)

Dans `compound` **et** `inc_dec`, juste après la lecture :

```rust
// après le load `current`, dans compound() ET inc_dec() :
if let Some(id) = target.as_local() {
    cg.drop_pending_local_store(id.0);   // le load a CONSOMMÉ le store d'init
}
```

Aucune régression : la suppression ne s'applique plus que sans lecture intercalée (`x = 2; x = 3;`, toujours correct).

> **Correctif architectural préféré** (A1, §7.3) : router la lecture des cibles `Local` à travers `load_local` plutôt qu'un `typed_load` brut → invariant rétabli *par construction* + store-forwarding -O0. À terme, déplacer la DSE en passe HIR.

#### Test manquant (T1) — démonstration

`compound_add_assign_compiles` (`assignment/tests.rs`) couvre **exactement** la forme du bug mais n'assert que :

```rust
let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
m.verify().unwrap();        // <- vérifie seulement la BONNE-FORMATION
```

Le miscompile produit de l'IR **bien formée et vérifiable** → le test passe. À l'opposé, `consecutive_stores_to_same_local_collapse_to_one` (chemin `=`, DSE *correcte*) assert bien `assert!(ir.contains("ret i32 3"))`. **L'asymétrie des assertions reflète l'asymétrie du bug.** Renforcement :

```rust
let ir = m.print_to_string().to_string();
assert!(ir.contains("store i32 1"), "init store must survive a compound read");
assert!(ir.contains("ret i32 3"),   "compound result must be correct");  // 1 + 2
```

…idem pour `post_inc_compiles` (`let x=0; x++;` → garder `store i32 0`, retourner `1`).

---

### 🟠 F2 — Le modèle de destructeurs ne compose pas avec l'héritage

**Sévérité : S2 (fuite systématique sur hiérarchies ; futur double-free/GEP faux quand l'héritage de champs atterrira).**

Trois trous **cumulatifs** dans `synth_dtor` (sema) → invocation de dtor (codegen).

#### F2.a — Pas de chaînage vers le destructeur de base

`lower_stack_dtor` (`stmt/dispatcher.rs`), `alloc/refcount.rs`, `alloc/array_free.rs` appellent **uniquement** le dtor de la classe concrète :

```rust
let Some(&dtor_fid) = cg.indices.destructors.get(&class) else { ... };
cg.mcg.builder.build_call(cg.resolve_function(dtor_fid)?, &[ptr.into()], ...)?;  // pas de super-dtor
```

`B extends A`, `A` possède `data : i8[]` → détruire un `B` n'appelle jamais `A::__dtor` → **`A.data` fuit**.

#### F2.b — `synth_dtor` ignore les champs hérités

`plan_for_class` (`hir_builder/synth_dtor.rs`) n'inspecte que `def.fields` (champs **propres**), jamais ceux de la base.

#### F2.c — Les champs `own<T>` mono-objet ne sont jamais libérés

`owned_field_cleanup` ne reconnaît que `Array{Dynamic}` et `HeapShared` ; `HeapOwned<T>` tombe dans `_ => None` → **fuite**. Documenté « out of scope » mais reste une fuite réelle.

#### F2.d — Landmine d'index GEP

`field_cleanup_stmt` utilise `index: field.index` (position dans `def.fields`). Correct **aujourd'hui** (pas d'héritage de champs → `def.fields` = layout complet). Dès que le layout `[base_fields | own_fields]` arrive, `index = i` ≠ offset réel → **free d'un mauvais champ** = corruption.

#### Correctif (consolidation, sans feature)

1. **Chaînage** : à la fin de tout corps de dtor (synthétisé *et* explicite), si `base = Some(b)` a un dtor, émettre `b::__dtor(this)` en **dernier** (LIFO). Point unique : passe sema estampillant `HirStmtKind::SuperDtorCall { base }`, consommé par codegen — *sema décide, codegen lit*.
2. **`HeapOwned<T>`** : ajouter `HeapOwned(inner) => RefcountDec | StackDtor` selon tier (le mécanisme existe).
3. **Index** : remplacer `field.index` par l'**offset de layout** (le même que les GEP de champ codegen) → robuste à l'héritage de champs.

> Aujourd'hui F2.a/b/c = **fuites** (pas de corruption). F2.d = **landmine** S1 le jour du layout `[base|own]`. À traiter **avant** de dé-gater l'héritage de champs.

#### Tests manquants (T2)

`synthesises_dtor_chains_to_base`, `inherited_heap_field_freed`, `owned_object_field_released`.

---

### 🟡 F3 — `return a.length;` fuit le buffer (drop trop conservateur)

**Sévérité : S3 (fuite, jamais d'UAF — direction « sûre »).**

`drop_insertion` (`hir_passes/drop_insertion/mod.rs`) saute le free de tout binding **lu syntaxiquement** par `return`/`throw` :

```rust
.filter(|id| !skip.contains(id))   // skip = collect_locals(returned_expr)
```

`collect_locals` collecte tout `LocalId` *référencé*. Le doc justifie « the read must outlive the cleanup ». Mais cela **confond *lecture* et *échappement*** :

```axle
fn f() : i64 {
    let buf : i64[] = malloc<i64>(n);
    return buf.length;     // buf "lu" -> SKIPPÉ -> jamais free -> FUITE
}                          // alors que seul l'entier `length` échappe
```

**Correctif** : remplacer `collect_locals(e)` par `collect_escaping_locals(e)` qui ne retient que les positions d'échappement réel (retour direct du local / stockage dans une structure retournée), pas les lectures de champ/longueur produisant un POD. Le critère d'échappement existe déjà dans `OriginMap` (escape analysis) — le réutiliser.

**Bonus — doc périmé** : le doc-comment de tête de `drop_insertion/mod.rs` affirme qu'aucun origin-map n'existe (« the analysis needs an origin map … »), alors que le `Walker` **possède déjà** `origins: OriginMap` + `owned_origins` qui collapse les alias. Viole CONV-031/CONV-035 — réécrire pour décrire l'état actuel.

---

### 🟠 F4 — `reachable_return` : `TryResources` classé « ne termine jamais » (landmine)

**Sévérité : S2 (latent — futur faux `E0001` dès dé-gatage de try-with-resources).**

`stmt_terminates` (`hir_checks/flow/reachable_return.rs`) range `TryResources` dans `=> false` :

```rust
| HirStmtKind::TryResources(_)   // <- non-terminant
| ... => false,
```

Donc `fn f(): i32 { try (r = open()) { return 1; } }` recevrait `E0001` « missing return » alors que le corps termine toujours.

**Latent** car `TryResources` est rejeté en amont par `unsupported_features.rs` (`E0703`). **Mais c'est un oubli manifeste** : l'auteur a bien traité `TryResources` dans la fonction sœur `body_can_break` (ligne 150 : `TryResources(tr) => body_can_break(&tr.body)`) tout en l'oubliant ici. L'asymétrie trahit l'oubli.

**Correctif (1 ligne)** :

```rust
HirStmtKind::TryResources(tr) => block_terminates(&tr.body),
```

**Test manquant** : `try_resources_returning_body_terminates` (unitaire, sans passer par `unsupported_features`).

---

### 🟡 F5 — `emit_unwind_terminator` : `undef` sur `ScalableVectorType`

**Sévérité : S3 (dépendance silencieuse à un type LLVM non gardé).**

`unwind.rs::emit_unwind_terminator` produit un `undef` du type de retour pour propager une exception frame par frame ; le bras `ScalableVectorType(t) => t.get_undef()` crée une dépendance silencieuse aux types SVE d'ARM. Aucune fonction Axle ne retourne aujourd'hui un vecteur scalable → bras mort ou comportement non spécifié. La roadmap §6.6 signale le même motif ailleurs.

**Correctif (cohérence)** : un helper unique `unsupported_scalable_return()` renvoyant un `internal_err` typé au lieu d'un `undef` muet, de sorte qu'une cible SVE échoue *bruyamment* avec un diagnostic plutôt que silencieusement.

---

## 3. Maintenance « exceptions / héritage de classes / héritage d'exceptions / try-catch »

> Section demandée explicitement. Verdict global : **l'appareillage est soigné et bien raisonné** (gestion fine de `finally`/cleanup/`defer`, ordre LIFO, propagation frame-par-frame via polling). Les points ci-dessous sont les zones à durcir.

### 3.1 Modèle d'exécution actuel (rappel vérifié)

Pas d'EH LLVM natif (`invoke`/`landingpad`) — bloqué par l'absence des primitives funclet MSVC dans inkwell. À la place, **modèle polling** :

```
throw e               ── dans un try-scope ──▶ store (ptr, class_id) dans les
                                               allocas du scope, branch -> dispatch_bb
                      ── hors try-scope ─────▶ __axle_throw(ptr, id) ; puis
                                               unhandled_exception+unreachable (main)
                                               OU return undef (autre fn)

call f()              ──▶ f() peut stasher l'exception dans un thread-local ;
                          emit_post_call_unwind_check : if axle_has_exception() {...}
                          (sauté si f ∉ may_throw — cf. §3.4)
```

`emit_dispatch_chain` (`exceptions/dispatch.rs`) : charge le `class_id` une fois, puis chaîne un `icmp eq` par id de la **closure de sous-classes** (`subclass_closure[Expected]`), réduits par `or` pour le multi-catch `X | Y`.

### 3.2 Hiérarchie d'exceptions (référence)

```
Throwable
├── Error  (OutOfMemoryError, StackOverflowError — non exposés)
└── Exception
    ├── RuntimeException (unchecked) : NullPointer, IllegalArgument,
    │     IllegalState, IndexOutOfBounds, Arithmetic, ClassCast,
    │     UnsupportedOperation, NoSuchElement, ConcurrentModification
    ├── IOException (checked) : FileNotFound, EOF, Socket, Connect, Http
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```

### 3.3 Ce qui est CORRECT (vérifié, à préserver)

- **`catch_id_set` / `subclass_closure`** : `catch e : Exception` couvre bien toutes les sous-classes (closure transitive estampillée par sema, lue par codegen — *contrat respecté*). Le fallback `vec![expected.0]` sur TypeId non enregistré est sain.
- **`finally` × sorties abruptes** : `return`/`break`/`continue`/`throw` à l'intérieur d'un try/catch exécutent bien le `finally` via `emit_finallies_above_depth` ; un `finally` qui sort abruptement *supersède* l'exception en vol (bloc terminé). Logique bien raisonnée.
- **Identité de classe cross-module** : un throw d'exception stdlib (compilée en bitcode) route via `axle_native_throw(name, message)` → résolution du class-id par nom au runtime (registre peuplé par le prologue de `main`), corrigeant le mismatch TypeId stdlib↔user.
- **`reachable_return` pour `TryCatch`** : `finally termine` OU (`try termine` ET `tous les catch terminent`) — sain.
- **`is_subclass_of`** (`assignability/mod.rs`) : parcours O(1) par index `types[cur].base`, garde `MAX_INHERITANCE_DEPTH` contre les cycles — sain.

### 3.4 Point vérifié & INVALIDÉ (transparence)

Hypothèse initiale : `may_throw` résout les méthodes via le couple **statique** `(class, method)`, donc un *override* qui throw alors que la base ne throw pas ferait sauter le poll → unsound.

**Invalidé** : le dispatch de méthode Axle est **statique** (`resolve_method_with_id` indexe directement `class.methods[idx]`, appel direct — **pas de vtable**). Le `(class, method)` résolu par sema *est* le callee réel. `may_throw` est donc **sound**. (Conséquence collatérale : Axle n'a pas de polymorphisme virtuel à l'exécution — un `B` rangé dans une variable `A` appelle `A::m`, pas `B::m`. C'est un **choix de design** documenté implicitement par le champ `devirtualize`, pas un bug — mais à *documenter* explicitement dans `language.md`, car contre-intuitif pour « OO à la TypeScript ».)

### 3.5 Points à durcir (exceptions/héritage)

1. **F2 (cf. §2)** : destructeurs × héritage — le plus important. Un `catch` qui détruit une exception sous-classe (quand l'héritage de champs landera) fuira/corrompra ses champs. **Bloquant avant héritage de champs.**
2. **Payload d'exception (connu §4.5 roadmap)** : `axle_native_throw` écrit dans un thread-local zéro de 24 octets ; `e.message` lu par un `catch (IOException e)` est vide, `e.code` = 0. `emit_native_throw_and_unwind` (`throw.rs`) charge `message` à l'offset 0 du payload (`ExceptionPayload { message, type_id }`) — **suppose que tout payload a `message` à l'offset 0**. Tant que les exceptions sont des placeholders zéro-champ, ce load lit potentiellement hors objet. À border par une assertion `offset_of!(ExceptionPayload, message) == 0` côté runtime, et par la garde de taille `size_of::<ExceptionBase>() <= 24` (roadmap §4.4).
3. **Checked vs unchecked (connu §5.4)** : sema accepte tout `throw e` dérivant d'`Exception` sans exiger la clause `throws` sur les *checked* (`IOException`/`ParseException`/`InterruptedException`). À raffiner (E0005) — c'est une garantie de l'utilisateur, pas une simple ergonomie.
4. **Catch multi-types & LUB** : la variable liée d'un `catch (X | Y e)` prend le type `Exception` (base commune). Documenté comme « future refinement ». Acceptable, mais à figer par un test : `e.message` doit rester accessible (membre garanti d'`Exception`), un accès à un champ propre de `X` doit être rejeté.

---

## 4. Architecture & responsabilités

### 🟠 A1 — La couche de 9 caches manuels (cause-racine de F1)

`BlockCaches` (`ctx/emit_state.rs`) porte **9 caches** qui ré-implémentent à la main, au moment de l'émission IR, ce que mem2reg/GVN/DSE font à -O1+ :

```
local_load_cache      heap_ptr_cache        heap_ptr_cache_fn
gep_cache             gep_value_cache       arith_cache
cast_cache            pending_local_stores  load_cache_block (sentinelle BB)
```

**Problème structurel** : la correction de ces caches dépend de ce que **chaque** site de lecture / écriture / clobber maintienne *correctement* leurs invariants d'invalidation. Ces invariants sont garantis **par convention et commentaires**, pas par le typage. Résultat : F1 (un seul site — `compound`/`inc_dec` — oublie `drop_pending_local_store`) suffit à produire un miscompile.

C'est la **dette d'architecture la plus coûteuse** du codegen : un optimiseur SSA fait à la main, éparpillé, sans garde-fou compilateur. Et cela **contredit deux fois** les objectifs du projet :
- le contrat « sema décide, codegen transcrit » (ces optimisations *sont* des décisions de forme) ;
- l'objectif explicite « on doit pouvoir optimiser plus facilement le HIR avant même LLVM ».

**Recommandation (§7.3)** : migrer store-forwarding / DSE / CSE en **passes HIR** (côté sema), où elles se font *structurellement* sur SSA et se testent en isolation. Codegen redevient un transcripteur — il émet `load`/`store` tels quels, LLVM-O1 finit le travail, et le -O0 reste correct (juste un peu plus de `load`/`store`, déjà l'attente à -O0). Étape intermédiaire à coût nul : router toute lecture de local par `load_local` (un seul point d'entrée maintenant l'invariant) — ce qui ferme F1 *par construction*.

### 🟡 A2 — Fuites « codegen décide » (contrat partiellement rompu)

Quatre fichiers d'`optimization/metadata/` dérivent des faits LLVM en faisant un `match` sur `HirType`, au lieu de lire un champ estampillé par sema :

| Fichier | `match HirType::` | Fait dérivé | Devrait être |
|---------|-------------------|-------------|--------------|
| `tbaa.rs` | 14 | classe d'alias TBAA | `HirAccess.metadata.alias_class` |
| `nonnull_md.rs` | 7 | `!nonnull` | `HirAccess.metadata.nonnull` |
| `branch_weights.rs` | 7 | poids de branche | `HirIf.branch_weight` |
| `range_md.rs` | 2 | `!range` | `HirAccess.metadata.range` |

Le watchdog `check_no_hir_walker_in_codegen.sh` ne traque que les signatures `fn(&HirExpr) -> bool/Option/…` ; un `match` sur un champ de type lui échappe. **Le projet classe lui-même ces sites comme des fuites** (roadmap §6.2). Recommandation alignée : créer `axle_hir::access::AccessMetadata { nonnull, align, alias_class, range }` + `HirIf.branch_weight`, les estampiller par des passes sema (`analysis/access_metadata.rs`, `analysis/branch_weights.rs`), et faire lire codegen.

### ⚪ A3 — `HirProgram.devirtualize` : champ mort

`HirProgram.devirtualize : HashMap<HirNodeId, Vec<DevirtCandidate>>` (`axle_hir/src/program/mod.rs`) et le type `DevirtCandidate` (`axle_hir/src/analysis.rs`) sont **déclarés mais jamais produits ni consommés** (grep `\.devirtualize` dans `axle_sema/src` + `axle_codegen/src` → 0 hit). C'est une analyse fantôme. Comme `HirProgram` est (partiellement) sérialisé dans `stdlib_meta.bin`, un champ mort est un coût silencieux. **Décision à prendre** : soit le retirer (consolidation), soit le brancher (mais ce serait une feature — donc retrait pour cet exercice).

### ⚪ A4 — `HirStmtKind::Unset` : variante dépréciée

`HirStmtKind::Unset(_)` apparaît dans les dispatchers exhaustifs (`reachable_return`, etc.) ; la roadmap PROP-019 acte « remove `unset` keyword (no longer in spec) ». Tant qu'il reste, chaque dispatcher exhaustif doit le router → bruit. À retirer une fois le lexer/parser nettoyé (hors périmètre feature, mais à tracer).

### 4.1 Synthèse responsabilités

| Responsabilité | Où c'est | Où ça devrait être | Finding |
|----------------|----------|---------------------|---------|
| Décider classe d'alias / nonnull / range / branch | codegen (`match HirType`) | sema (champ estampillé) | A2 |
| Store-forwarding / DSE / CSE | codegen (caches manuels) | sema (passe HIR SSA) | A1 |
| Invariant « read consomme le pending store » | éparpillé (1 site oublié) | un point unique (`load_local`) | F1 |
| Libérer les champs d'un objet (y.c. hérités/base) | partiel (`synth_dtor`, propres seulement) | sema (chaînage base + tous tiers) | F2 |
| Distinguer échappement vs lecture en `return` | confondu (`collect_locals`) | escape (`OriginMap`) | F3 |

---

## 5. Consolidation : doublons, helpers, nommage, découpage

> Le projet est déjà très propre sur ce plan (SSOT ABI/labels/limits/messages enforced par watchdogs). Reste les opportunités *non grep-ables*.

### 5.1 Doublons à factoriser en helpers (bien nommés)

| Doublon | Sites | Helper proposé | Où |
|---------|-------|----------------|-----|
| Lecture d'un slot local (load + cache + `drop_pending`) | `load_local`, `compound`, `inc_dec`, `assign`(lvalue) | `cg.read_local_slot(id, ty) -> BasicValue` (point unique de l'invariant F1) | `expr/leaves/locals.rs` |
| Invocation de dtor (`destructors.get` + `resolve_function` + `build_call`) | `lower_stack_dtor`, `refcount.rs`, `array_free.rs` | `cg.invoke_dtor(class, ptr)` (+ chaînage base, cf. F2) | `alloc/dtor_invoke.rs` (nouveau) |
| `undef` du type de retour (match 7 variantes `BasicTypeEnum`) | `unwind.rs` (et autres sites SVE) | `cg.undef_of_return(fn) -> Result<BasicValue>` avec garde SVE → `internal_err` (F5) | `ctx/llvm_helpers.rs` |
| Sérialisation closure sous-classes ↔ id-set | `subclass_closure` (sema) + `catch_id_set` (codegen) | déjà bien séparé — RAS |
| Promotion numérique (i8→i64 / f32→f64) | `coerce_numeric`, `promote_pair`, `assignability::promote_numeric` | `axle_hir::numeric_promotion::promote` (roadmap 10.6) | `axle_hir` |

### 5.2 « Notion → classe avec état dans `self` + appels chaînés »

Le projet le fait déjà bien (`ProgramCodegen`, `EmitState`, `LowerCtx`, `FunctionCtx`, `RuntimeCall` builder, `TryCatchLayout`, `SpawnArgsPlan`). Ajout recommandé, cohérent avec F1/A1 :

- **`SlotAccess<'cg>`** — encapsuler la lecture/écriture d'un slot local (load cache, pending store, heap-ptr cache) derrière une mini-API à appels chaînés : `cg.slot(id).read(ty)?` / `cg.slot(id).store(v, ty)?`. Tous les invariants d'invalidation vivent dans *un* type → F1 et les futurs bugs de cache deviennent structurellement impossibles. C'est la version « objet » du correctif A1 intermédiaire.

### 5.3 Découpage de fichiers (CONV-017 : ≤ 450 LoC prod)

Tous les fichiers *de production* sont ≤ 450 (watchdog vert). Les > 400 restants sont surtout des `tests.rs` (hors comptage). Le seul > 400 *prod* signalé par la roadmap, `transforms/uninit_alloc.rs` (515), semble déjà splitté (mesure actuelle 340). RAS bloquant ; surveiller `range.rs` (412) et `method.rs` (409), proches du plafond.

### 5.4 Simplifications syntaxiques (match / if-assign superflus)

- `unwind.rs` : le `match ret_ty { None => …, Some(ret_ty) => match ret_ty {…} }` se simplifie en `if let Some(ret) = … else { build_return(None) }` + helper `undef_of` (5.1).
- `record_gep_store_forwarding` : le `match target { Index => …, Field|Deref => …, Local|Param|Error => {} }` est correct mais le bras vide `{}` gagnerait un commentaire « no-op : GEP cache non concerné » (déjà partiellement présent).

---

## 6. Lacunes de tests (« absolument tout doit être testé »)

Le socle est large (~1174 tests, 9 invariants cross-pass, visitor post-order). Lacunes ciblées repérées :

| Id | Lacune | Test(s) à ajouter |
|----|--------|-------------------|
| **T1** | Tests codegen = `m.verify()` seulement → ne détectent pas les miscompiles de *valeur* (F1) | Renforcer `compound_add_assign_compiles`, `post_inc_compiles` : assert présence du store d'init + valeur (`ret i32 3`). **Généraliser** : toute fixture de codegen sur une locale mutée doit asserter l'IR de valeur, pas que `verify()`. |
| **T2** | Exceptions × cleanup × héritage de bout en bout | `catch` qui détruit une sous-classe → dtor base appelé (F2) ; `throw` dans une boucle avec `defer free(p)` → free émis avant unwind. |
| **T3** | `reachable_return` × `TryResources` corps qui `return` | `try_resources_returning_body_terminates` (F4). |
| **T4** | `drop_insertion` × `return <lecture-partielle>` | `return_reading_field_does_not_skip_array_free` (F3). |
| **T5** | Affectation composée *après* mutation (`let mut x=1; x=2; x+=3;`) | Vérifie que F1 ne régresse pas dans la chaîne store→store→compound. |
| **T6** | `synth_dtor` × `HeapOwned<T>` champ | `owned_object_field_released` (F2.c). |
| **T7** | Property-based (roadmap 16.2) | `const_fold` idempotent ; `escape::collector` monotone ; AST↔HIR roundtrip — *infra* à poser. |

**Principe directeur (à inscrire dans CONVENTIONS)** : *un test de codegen qui n'assert que `m.verify()` est insuffisant pour toute fonction qui calcule une valeur observable — il doit asserter l'IR de valeur (constante de retour, présence/absence de store précis).* C'est exactement la maille qui aurait attrapé F1.

---

## 7. Architecture corrigée (schémas ASCII)

### 7.1 Pipeline actuel (vérifié) — vue d'ensemble

```
            ┌───────────────────────── axle_sema (L2) ─────────────────────────┐
  source ──▶│ LEXER ─▶ PARSER ─▶ AST                                            │
            │                     │                                             │
            │   SemaPipeline::run (hir_builder/pipeline/orchestrate.rs)         │
            │   ┌──────────────────────────────────────────────────────────┐   │
            │   │ 1. synthesize        prelude · imports · class-bases       │   │
            │   │ 2. register_names    preregister_ids · preregister_sigs    │   │
            │   │ 3. lower_bodies      lower_declarations (AST -> HIR)        │   │
            │   │ 4. freeze            naming.ids.freeze()  [write-once]      │   │
            │   │ ── gate: errors.is_empty() ───────────────────────────────│   │
            │   │ 5. synth_dtor::run   destructeurs implicites (F2 ici!)     │   │
            │   │ 6. run_pre_check     const_fold · peephole · escape-promote│   │
            │   │ 7. run_blocking_checks  (ordre déclaratif, checks_run.rs): │   │
            │   │       Ownership ─▶ RefcountBalance ─▶ DropInsertion (F3)   │   │
            │   │       ─▶ ExceptionCheck ─▶ Flow (reachable_return, F4)     │   │
            │   │       ─▶ Range ─▶ Closeable ─▶ …                           │   │
            │   │ 8. run_post_check    inline_trivial · strength_reduce ·    │   │
            │   │       dce · uninit_alloc · monotonic_break · auto_vectorize│   │
            │   │       · slot_class                                         │   │
            │   │ 9. run_analyses (read-only, estampillent le HIR):          │   │
            │   │       may_throw · tail_call · purity · termination ·       │   │
            │   │       arena_usage · ffi_string_ownership · ctor_init ·     │   │
            │   │       loop_shape · alloc_routing · loop_arena_scope ·      │   │
            │   │       loop_unroll · index_signedness · main_signature ·    │   │
            │   │       param_abi_attrs · load_abi_attrs · inline_decision · │   │
            │   │       subclass_closure                                     │   │
            │   │ 10. assert_invariants (debug)                              │   │
            │   └──────────────────────────────────────────────────────────┘   │
            │                     │ HirProgram (entièrement estampillé)         │
            └─────────────────────┼─────────────────────────────────────────────┘
                                  ▼
            ┌───────────────────────── axle_codegen (L3) ──────────────────────┐
            │  Compiler::compile_module  (3 passes, program_codegen.rs)         │
            │   ① declare user types                                            │
            │   ② declare function signatures ─▶ ModuleCg::freeze() [write-once]│
            │   ③ emit each function body  (dispatch_stmt / dispatch_expr)      │
            │  ─▶ link_in_module(STDLIB_BITCODE + RUNTIME_BITCODE)              │
            │  ─▶ run_passes("default<O…>")  [LLVM New Pass Manager]           │
            │  ─▶ module_to_binary  ─▶  lld  ─▶  binaire                       │
            └───────────────────────────────────────────────────────────────────┘

  LÉGENDE :  ─▶ flux de données     │ │ frontière de crate
             (F2/F3/F4 = emplacement exact des bugs dans le pipeline)
```

### 7.2 Frontière de responsabilité — ÉTAT ACTUEL (fuites)

```
        ┌─────────────── sema DÉCIDE ───────────────┐   ┌──── codegen LIT ────┐
        │ may_throw, tail_call, purity, termination, │   │ lit chaque champ    │
        │ alloc_routing, index_signedness, slot_class│──▶│ estampillé          │  ✅ contrat OK
        │ subclass_closure, ctor_init, …             │   │                     │
        └────────────────────────────────────────────┘   └─────────────────────┘

        ┌──── ZONE GRISE : codegen DÉCIDE (fuites A2) ─────────────────────────┐
        │  tbaa (alias class)   nonnull   branch_weight   range                │  ⚠️ A2
        │  ▲ match HirType ── invisible au watchdog                            │
        └──────────────────────────────────────────────────────────────────────┘

        ┌──── ZONE NOIRE : codegen OPTIMISE à la main (A1) ────────────────────┐
        │  9 caches : load/heap-ptr/gep/gep-value/arith/cast + pending_stores  │  🔴 A1
        │  invariants par convention ── 1 oubli = F1 (miscompile)              │
        └──────────────────────────────────────────────────────────────────────┘
```

### 7.3 Frontière de responsabilité — ÉTAT CIBLE (consolidé)

```
        ┌──────────────────────── sema DÉCIDE (élargi) ───────────────────────┐
        │  + access_metadata  : AccessMetadata{nonnull, align, alias_class,    │
        │                        range}  ── absorbe A2                         │
        │  + branch_weights   : HirIf.branch_weight                            │
        │  + HIR-SSA opt pass : store-forward · DSE · CSE  ── absorbe A1       │
        │      (mem2reg structurel sur le HIR, TESTABLE en isolation,          │
        │       sert l'objectif "optimiser le HIR avant LLVM")                 │
        └──────────────────────────────┬───────────────────────────────────────┘
                                        │ HirProgram (tous faits estampillés)
                                        ▼
        ┌──────────────────────── codegen TRANSCRIT (pur) ────────────────────┐
        │  • lit AccessMetadata -> émet !nonnull / !align / !tbaa / !range     │
        │  • lit branch_weight  -> émet !prof                                  │
        │  • SlotAccess<'cg>    -> read/store de local via UN type            │
        │      (invariant pending-store impossible à oublier ── ferme F1)      │
        │  • invoke_dtor(class) -> appelle dtor + chaîne la base (ferme F2.a)  │
        │  • émet load/store tels quels ; LLVM-O1 fait GVN/DSE/mem2reg         │
        └──────────────────────────────────────────────────────────────────────┘

  GAIN :  - F1 fermé par construction (1 point de lecture de slot)
          - A1/A2 reconvertis en champs HIR (contrat restauré)
          - codegen redevient transcripteur ── plus simple à auditer
          - les optimisations -O0 deviennent des passes HIR testables
```

### 7.4 Sous-système destructeurs — ÉTAT CIBLE (ferme F2)

```
  synth_dtor::run (sema)                         drop / refcount / array_free (codegen)
  ─────────────────────                          ──────────────────────────────────────
  pour chaque classe C :                         invoke_dtor(C, ptr) :
    champs propres OWNED ──┐                         appelle C::__dtor(ptr)
      T[]        -> FreeArray                         └─ (le corps de C::__dtor finit par)
      Shared<U>  -> RefcountDec                          SuperDtorCall{ base } estampillé
      own<T>     -> RefcountDec/StackDtor  ◀── F2.c          │
    + offset = LAYOUT index ◀── F2.d                         ▼
    + SuperDtorCall{ base } en dernier ◀── F2.a/b      invoke_dtor(base, ptr)  (récursif)

  LÉGENDE : ◀── = correctif appliqué ici
            l'ordre LIFO (sous-classe puis base) est garanti par l'estampillage sema
```

---

## 8. Plan algorithmique complet (arbre d'appel)

> Arbre d'appel **réel** (fonctions existantes, vérifiées par lecture) annoté des **points d'insertion des correctifs** (`◀── Fx`). Les noms en `« … »` sont les helpers *proposés* (consolidation). Chaque dispatcher est **exhaustif** (pas de `_` prématuré) — un nouveau variant casse la compilation, jamais le runtime.

### 8.1 Front-end sema — arbre d'appel

```
analyze_with_opts(program, opts)                              [lib.rs]
└─ hir_builder::build_hir_with_opts
   └─ SemaPipeline::new(ast, ctx).run()                       [pipeline/orchestrate.rs]
      ├─ synthesize()
      │  ├─ synthesis::synthesize_prelude(ctx)
      │  ├─ synthesis::synthesize_imports(ctx, ast)
      │  └─ synthesis::synthesize_user_class_bases(ctx, ast)
      ├─ register_names()
      │  ├─ passes::preregister_ids(ctx, ast)
      │  └─ passes::preregister_signatures(ctx, ast)
      ├─ lower_bodies()
      │  └─ passes::lower_declarations(ctx, ast)
      │     └─ function::convert_* ─▶ stmt::convert_statement ─▶ {dispatch exhaustif}
      │        ├─ stmt::var_decl            (init-at-decl)
      │        ├─ stmt::exceptions::throw            ◀── gate uses_exceptions
      │        │     └─ lower_thrown ─▶ {New rejeté | Call(ctor) -> new_expr | sinon convert}
      │        ├─ stmt::exceptions::try_catch
      │        │     ├─ block::convert(try)
      │        │     ├─ lower_catch(c)  [alloc LocalId + push current_locals + with_scope]
      │        │     └─ block::convert(finally?)
      │        ├─ stmt::exceptions::try_resources    [with_scope ─▶ resources + body]
      │        └─ stmt::{loops, if, match, …}
      ├─ freeze()                          naming.ids.freeze() + next_node_id
      ├─ synth_dtor::run(program)          ◀── F2 (chaînage base, own<T>, layout-index)
      │  ├─ collecte explicit + all_dtors
      │  ├─ plan_for_class(tid, def, …)    [owned_field_cleanup par champ]   ◀── F2.b/c
      │  └─ build_body ─▶ field_cleanup_stmt {FreeArray | RefcountDec}        ◀── F2.d
      ├─ run_pre_check(program, cfg)       [transforms/pipeline.rs]
      │  ├─ const_fold::fold_program
      │  ├─ peephole::run
      │  └─ escape::run  (HeapAlloc -> StackAlloc / ArenaAlloc)
      ├─ run_blocking_checks(program, errors, flags)   [checks_run.rs, ordre déclaratif]
      │  ├─ Ownership          checks::ownership::check
      │  ├─ RefcountBalance    transforms::refcount_balance::run   (requires Ownership)
      │  ├─ DropInsertion      transforms::drop_insertion::run     (requires RefcountBalance)
      │  │     └─ Walker::rewrite_block ─▶ handle_stmt
      │  │        └─ emit_exit_decs(skip)  ◀── F3 : skip = «collect_escaping_locals» (pas collect_locals)
      │  ├─ ExceptionCheck     checks::exception_check::check
      │  ├─ Flow               checks::flow (reachable_return)
      │  │     └─ stmt_terminates {dispatch exhaustif}
      │  │        └─ TryResources(tr) => block_terminates(&tr.body)   ◀── F4
      │  ├─ Range              checks::range
      │  └─ Closeable          checks::closeable_check
      ├─ run_post_check(program, cfg)
      │  └─ inline_trivial · strength_reduce · dce · uninit_alloc ·
      │     monotonic_break · auto_vectorize · slot_class
      ├─ run_analyses()        analysis::run_all
      │  ├─ may_throw::compute      [SOUND : dispatch statique]
      │  ├─ tail_call · purity · termination · arena_usage ·
      │  ├─ ffi_string_ownership · ctor_init · loop_shape · alloc_routing ·
      │  ├─ loop_arena_scope · loop_unroll · index_signedness ·
      │  ├─ main_signature · param_abi_attrs · load_abi_attrs · inline_decision ·
      │  ├─ subclass_closure::run     [closure transitive -> exceptions codegen]
      │  └─ « access_metadata::run »  ◀── A2 (nouveau : nonnull/align/alias_class/range)
      │     « branch_weights::run »   ◀── A2 (nouveau : HirIf.branch_weight)
      │     « hir_ssa_opt::run »      ◀── A1 (nouveau : store-forward/DSE/CSE sur HIR-SSA)
      └─ assert_invariants()   [debug] assert_well_formed · assert_analyses_ran · validate_references
```

### 8.2 Back-end codegen — arbre d'appel

```
Compiler::compile_hir_to_binary(hir, out)                     [compiler.rs]
└─ compile_module(hir, ctx, name)
   ├─ ProgramCodegen::run  (3 passes)                          [ctx/program_codegen.rs]
   │  ├─ ① decl_types::declare_user_types
   │  ├─ ② functions::declare  (par fn) ─▶ ModuleCg::declare_function
   │  │     └─ ModuleCg::freeze()        [write-once : assert !frozen]
   │  └─ ③ functions::emit_body  (par fn)
   │        └─ dispatch_stmt::lower_block ─▶ lower_stmt {dispatch exhaustif — stmt/dispatcher.rs}
   │           ├─ VariableDecl   ─▶ var_decl::lower_variable_decl
   │           │     [store init ; record_local_load ; record_pending_local_store]
   │           ├─ Expression     ─▶ dispatch_expr::lower {dispatch exhaustif — expr/dispatcher.rs}
   │           │     ├─ Local(id) ─▶ leaves::locals::load_local
   │           │     │     [cached_local_load | build_load + record + drop_pending]  ✅ invariant ici
   │           │     ├─ Assign    ─▶ assignment::assign
   │           │     ├─ Compound  ─▶ assignment::compound
   │           │     │     └─ « cg.read_local_slot(id) »  ◀── F1 (drop_pending après le load)
   │           │     ├─ IncDec    ─▶ assignment::inc_dec
   │           │     │     └─ « cg.read_local_slot(id) »  ◀── F1
   │           │     ├─ Call ─▶ calls::lower_call {dispatch exhaustif des HirCallTarget}
   │           │     │     ├─ Function(id)        ─▶ lower_llvm_call(…, Some(id))
   │           │     │     ├─ Method{class,method}─▶ resolve_method_with_id ─▶ lower_llvm_call
   │           │     │     ├─ Constructor(ty)      ─▶ allocation::heap_alloc
   │           │     │     ├─ Builtin / VectorBuiltin ─▶ builtins::*
   │           │     │     └─ Lambda / Import      ─▶ internal_err / unsupported   [exhaustif]
   │           │     │        └─ après tout user-call : emit_post_call_unwind_check
   │           │     │           if axle_has_exception() { route try-scope | propagate }
   │           │     └─ {Field, Index, Arith, Bit, Cmp, Cast, …}
   │           ├─ Throw          ─▶ exceptions::lower_throw
   │           │     ├─ try-scope présent ─▶ emit_finallies_above_depth ;
   │           │     │     emit_cleanups_above_depth ; scope.store_and_branch
   │           │     └─ sinon ─▶ emit_finallies_above_depth(0) ; unwind_chain::run ;
   │           │           {emit_native_throw_and_unwind | emit_runtime_throw}
   │           ├─ TryCatch       ─▶ exceptions::lower_try_catch
   │           │     ├─ TryCatchLayout::allocate
   │           │     ├─ finally? ─▶ finally_stack.push
   │           │     ├─ emit_try_body_with_scope  (push TryScope ; lower_block ; pop)
   │           │     ├─ emit_dispatch_chain  (load class_id ; per-catch match_any_id sur
   │           │     │     subclass_closure ; branch handler|next)
   │           │     ├─ emit_catch_handlers  (bind var ; lower body ; branch finally|exit)
   │           │     ├─ emit_rethrow_tail    (finally inline ; rethrow_exception)
   │           │     └─ finally_bb           (lower finally ; branch exit)
   │           ├─ StackDtor{class,ptr} ─▶ « invoke_dtor(class, ptr) »  ◀── F2.a (chaîne base)
   │           ├─ FreeArray / Free / RefcountDec / StringFree / MutexDestroy
   │           ├─ Return ─▶ exit::lower_return  (cleanups + defers + arena reset)
   │           └─ {Break, Continue, Synchronized, Defer, SuperCall, ArrayFill,
   │              ArrayCopy, NestedItem, Unset(déprécié A4), Error}        [exhaustif]
   ├─ link_in_module(STDLIB_BITCODE) ; link_in_module(RUNTIME_BITCODE)
   ├─ run_passes("default<O…>")          [LLVM New Pass Manager : GVN/DSE/mem2reg/…]
   └─ module_to_binary_with_machine ─▶ lld ─▶ binaire
```

### 8.3 Principe « jamais d'imprévu »

- **Dispatchers exhaustifs partout** (CONV-003/028) : `expr/dispatcher.rs`, `stmt/dispatcher.rs`, `calls::lower_call`, `stmt_terminates`, `HirVisit` — chaque nouveau variant *casse la compilation*. À préserver absolument ; aucun `_ =>` ne doit apparaître.
- **Tables write-once gelées** (`naming.ids.freeze`, `ModuleCg::freeze`) : tout push tardif `assert!`. À préserver.
- **Invariants de cache → un point unique** (`read_local_slot` / `SlotAccess`) : transforme « invariant respecté par convention sur N sites » en « invariant tenu par 1 type » (ferme F1 et la classe entière).
- **Faits = champs estampillés** : tout `match HirType` qui *décide* (A2) migre vers un champ + une passe sema → un nouveau cas se traite dans la passe, pas dans codegen.

---

## 9. Plan d'exécution priorisé

| Ordre | Finding | Action | Effort | Risque | Dépend de |
|-------|---------|--------|--------|--------|-----------|
| 1 | **F1** | `drop_pending_local_store(id)` après le load dans `compound` + `inc_dec` ; renforcer T1/T5 | XS | nul | — |
| 2 | **F4** | `TryResources(tr) => block_terminates(&tr.body)` ; test T3 | XS | nul | — |
| 3 | **F3** | `collect_escaping_locals` au lieu de `collect_locals` dans `emit_exit_decs` ; corriger doc ; test T4 | S | faible | OriginMap (existe) |
| 4 | **F5** | helper `undef_of_return` avec garde SVE → `internal_err` | S | nul | — |
| 5 | **A3/A4** | retirer `devirtualize` (mort) ; tracer retrait `Unset` | S | nul | — |
| 6 | **F2** | `invoke_dtor` + `SuperDtorCall` (chaînage) ; `HeapOwned<T>` dans `owned_field_cleanup` ; offset = layout-index ; tests T2/T6 | M | moyen (mémoire) | **avant** héritage de champs |
| 7 | **A1 (étape 1)** | introduire `SlotAccess<'cg>` / `read_local_slot` ; router toutes lectures de local ; F1 fermé par construction | M | moyen | F1 |
| 8 | **A2** | `AccessMetadata` + `HirIf.branch_weight` + passes sema ; codegen lit | L | moyen | — |
| 9 | **A1 (étape 2)** | migrer store-forward/DSE/CSE en passe HIR-SSA ; codegen = transcripteur | XL | élevé | A1-étape1, A2 |

**Lecture du plan** : les items 1–5 sont des correctifs *chirurgicaux* à coût quasi nul et risque nul — à faire immédiatement (ferment 4 bugs, dont le miscompile S1). L'item 6 (mémoire/héritage) est **bloquant avant tout dé-gatage de l'héritage de champs**. Les items 7–9 sont le **grand chantier de consolidation d'architecture** qui sert directement l'objectif « optimiser le HIR avant LLVM » et restaure le contrat « sema décide, codegen transcrit » — à planifier mais non urgent (le code est correct une fois F1 fermé).

### Garde-fous à inscrire (CONVENTIONS)

1. **CONV-T1** : un test de codegen sur une fonction calculant une valeur observable doit asserter l'IR de valeur, pas seulement `m.verify()`.
2. **CONV-A1** : toute lecture/écriture d'un slot local passe par `SlotAccess` (interdiction du `typed_load`/`build_load` brut sur un pointeur de local) — futur watchdog grep.
3. **CONV-F2** : tout corps de destructeur (synthétisé ou explicite) chaîne le dtor de base ; tout champ heap (y compris `own<T>` et hérité) est libéré — invariant testé.

---

## Annexe — Watchdogs CI (état vérifié)

Les 23 `tools/check_*.sh` passent tous au moment de l'audit :
`check_layers`, `check_file_lengths`, `check_no_unwrap`, `check_no_panic_family`, `check_no_dummy_span`, `check_no_typeid_zero`, `check_no_inline_abi_symbol`, `check_no_inline_ll_label`, `check_no_inline_threshold`, `check_no_format_in_diag`, `check_no_debug_format_in_diag`, `check_no_kind_match_outside_dispatcher`, `check_no_hir_visit_in_codegen`, `check_no_hir_walker_in_codegen`, `check_no_hir_stmt_walk_wildcard`, `check_no_manual_full_hir_walk`, `check_no_state_mirror_in_emit_state`, `check_no_handwritten_hir_function_literal`, `check_no_temporal_marker`, `check_static_fn_dispatch`, `check_unsupported_in_codegen` (13/13 baseline).

**Watchdogs à ajouter** (pour fermer les angles morts révélés) :
- `check_no_value_only_verify_in_codegen_tests.sh` — détecte un test de codegen dont la seule assertion est `m.verify()` (angle mort de F1/T1).
- `check_no_hirtype_match_in_metadata.sh` — interdit `match … HirType::` sous `optimization/metadata/` (angle mort de A2 ; le watchdog actuel ne voit que les signatures `fn(&HirExpr)->…`).
- `check_no_raw_local_load_outside_slot_access.sh` — interdit `typed_load`/`build_load` sur le pointeur d'un local hors `SlotAccess` (verrouille le correctif A1, prévient toute récidive de F1).
