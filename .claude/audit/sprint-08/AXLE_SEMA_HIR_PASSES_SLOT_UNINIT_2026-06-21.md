# Audit sûreté — `hir_passes/slot_class/` + `hir_passes/uninit_alloc/`

**Thématique** : classification des slots (Direct vs Alloca) et suppression du zéro-fill sur les allocations tableau dont une boucle écrit chaque élément (uninit). Axe central demandé : **prouver qu'aucune lecture de mémoire non initialisée n'est possible**, et plus largement traquer la sûreté mémoire (leak / double-free / use-after-free / lecture uninit).

**Sévérité dominante** : **S1** — une fenêtre d'allocation (tableau zéro-fill de 512 octets à 32 Kio) bascule du tier *stack* vers le tier *heap* APRÈS que la passe de drop a décidé « rien à libérer », ce qui produit une fuite mémoire silencieuse et déterministe.

**Risque de régression de la correction proposée** : faible. Le correctif principal est une garde supplémentaire dans `uninit_alloc` (refuser de poser `uninit_ok` quand le buffer aurait été *stack*), strictement plus conservateur ; il ne peut que **conserver** un zéro-fill, jamais en supprimer un de plus. Les samples `compile_pass` et les invariants restent verts.

---

## Ce qui est SAIN (calibrage, pour éviter une correction destructrice)

Avant les findings, l'essentiel du périmètre résiste à l'analyse adverse ; il ne faut pas y toucher :

- **La preuve d'exhaustivité de `uninit_alloc` est correcte sur l'axe « lecture uninit ».** `for_loop_writes_all` (`detect.rs:52`) exige conjointement : range exclusif `0..count` avec `count` = le `N` du `ArrayRepeat` (`detect.rs:65-70`) ; aucun `break`/`continue`/`return`/`throw` dans le corps (`block_can_divert`, `local_uses.rs:95`) ; aucune mutation de l'induction `idx` (`stmts_mutate_local`, `local_uses.rs:161`) ; **exactement un** store top-level `local[idx] = …` (`total_writes == 1`, `detect.rs:112`) ; aucune référence à `local` ailleurs (RHS du store, autres statements, et la tail `body.result` — `detect.rs:95-111`). Un store imbriqué dans un `if`/`while`/`for` retombe en `StoreShape::OtherStmt` puis est rejeté par `stmt_references_local` (`detect.rs:99-103`). Un store partiel (`arr[i].champ = …`) est un `HirLValue::Field` → `OtherStmt` → rejeté. Conclusion : **aucun chemin où un élément reste non écrit puis lu par du code utilisateur n'a été trouvé** via la boucle de remplissage. C'est bien « correctness pass first ».
- **La symétrie alloc-site / free-site est correcte en isolation.** `classify_array_buffer_init` (`alloc_routing/strategy.rs:51`) et la décision de tier `decide_array_repeat` (`strategy.rs:166`) consomment toutes deux le **même** `uninit_ok`, donc — *à `uninit_ok` figé* — le plan de drop ne peut pas diverger de la stratégie d'alloc. Le bug du finding 1 ne vient pas d'une divergence de logique mais d'une divergence **temporelle** (voir plus bas).
- **`slot_class` est sûr.** `record_lvalue_mutation` n'attribue pas une écriture *à travers* un pointeur (`arr[i]=v` sur `HeapOwned`) au slot lui-même (`mutation_visitor.rs:51-65`), ce qui est correct : le slot ne contient que le pointeur. La prise d'adresse `&arr[i]` est bien attribuée à la racine `arr` (`mutation_visitor.rs:80-84` + `root_binding_of_expr`), donc un local dont l'adresse fuit reste `Alloca`. Le défaut `Alloca` (jamais `Direct`) garantit qu'une erreur d'analyse retombe sur le chemin adressable — jamais sur une lecture SSA d'une valeur non définie. Pas de lecture uninit possible de ce côté.
- **`fits_in_ssa_value` exclut bien les agrégats** (`Array`, struct/classe par valeur, `Tuple`, `Range`) qui ont besoin d'une alloca pour leurs GEP (`classify.rs:280`), et `apply_locals` impose ce prédicat avant de descendre vers `Direct` (`slot_class/mod.rs:85`). Sain.
- **Idempotence de `uninit_alloc`** : `decl_array_zero_count` bail si `uninit_ok` est déjà vrai (`detect.rs:33-36`), et l'overflow du `count*size` est géré par `checked_mul` côté drop (`strategy.rs:95`) et `saturating_mul` côté lowering (`collections.rs:117`). Aucun débordement exploitable trouvé sur ce chemin.

---

## Finding 1 — Fuite mémoire : `uninit_alloc` fait passer un tableau du tier *stack* au tier *heap* après que `drop_insertion` a renoncé à le libérer  **[S1]**

### Le fait

L'ordre des passes est figé :

1. `drop_insertion` s'exécute dans `run_blocking_checks` (`checks_run.rs:109-120`, `registry()` ligne 268), **avant** `run_post_check`.
2. `uninit_alloc` s'exécute dans `run_post_check` (`pipeline.rs:274-282`), **après** les checks.
3. `alloc_routing` (qui *stampe* la stratégie) s'exécute encore plus tard, dans `run_analyses` (`hir_analyses/mod.rs:114`).

Or `drop_insertion` calcule le plan de libération à partir de `uninit_ok` **tel qu'il est au moment où il tourne** :

```rust
// hir_passes/drop_insertion/handle_stmt.rs:239
if let Some(plan) = decl.init.as_ref().and_then(classify_array_buffer_init) {
    // … enregistre un DropArray …
}
```

et `classify_array_buffer_init` route via `decide_array_repeat(value, count, *uninit_ok)` (`strategy.rs:58-63`), dont le tier *stack* renvoie « pas de free » :

```rust
// alloc_routing/strategy.rs:80-86  (buffer_drop)
HirAllocStrategy::StackAlloca
| HirAllocStrategy::ArenaBump
| HirAllocStrategy::SharedAlloc
| HirAllocStrategy::StdlibFfiHandle => None,   // ← jamais libéré
```

Pour un tableau zéro-fill dont `512 < N*sizeof ≤ 32 Kio` (le local est typé `HeapOwned<T>` par `promote_array_size`, `var_decl.rs:238-240`, mais le *backing* est choisi par la stratégie), à `uninit_ok = false` la stratégie est `StackAlloca` (`strategy.rs:194`). Donc `drop_insertion` n'enregistre **aucun** `DropArray`.

Ensuite `uninit_alloc::run` bascule `uninit_ok = true` (`uninit_alloc/mod.rs:88-98`). `alloc_routing` recalcule alors :

```rust
// alloc_routing/strategy.rs:181-186
if uninit_ok {
    if use_huge_allocator(total) { return HirAllocStrategy::HugeAlloc; }
    return HirAllocStrategy::LibcMalloc;   // ← n'est plus StackAlloca
}
```

Et codegen, voyant `uninit_ok`, **ignore la stratégie** et fait un malloc inconditionnel :

```rust
// codegen aggregates/array/repeat.rs:35-38
if uninit_ok {
    let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
    return Ok(buffer.into());
}
```

Résultat : un buffer **malloc'd** dont **personne n'enregistre la libération** (le plan de drop a été figé sur « stack, rien à libérer »).

Cas reproducteur (dans la fenêtre 512 o – 32 Kio, ne s'échappe pas du scope) :

```text
fn kernel() : i32 {
    let a : i32[1000] = i32[1000];     // 4000 octets : > 512, < 32 Kio → tier stack à uninit_ok=false
    for (idx of 0..1000) { a[idx] = idx; }  // remplissage exhaustif → uninit_alloc bascule le flag
    return a[0];
}                                       // a était "stack" pour drop_insertion → aucun free
                                        // a est malloc'd par codegen → 4000 octets fuités à chaque appel
```

Sous le seuil `STACK_ARRAY_BYTES_THRESHOLD` (512 o, `limits.rs:50`) le constructeur produit un `ArrayInit` inline (`collections.rs:118-130`), jamais un `ArrayRepeat` — donc les très petits tableaux échappent au bug. La fenêtre exacte est **512 octets < taille ≤ 32 Kio** : précisément les noyaux numériques que `uninit_alloc` vise (le `//!` du module cite « head of every benchmark / numerical kernel »).

### Pourquoi c'est un risque / un bug

C'est une fuite mémoire **déterministe et silencieuse** : chaque appel à la fonction perd le buffer. Sur un kernel appelé en boucle (le profil cible de la passe), c'est une fuite non bornée. La passe est annoncée iso-sémantique (perf only) mais change un fait mémoire observable : `stack` (récupéré au retour de frame) vs `heap` (à libérer explicitement). Le test `uninit_ok_skips_calloc_tier` (`alloc_routing/tests.rs:94`) utilise volontairement `count = 20_000` (80 Kio, déjà > 32 Kio donc déjà *heap* avec ou sans uninit) — il ne couvre pas la fenêtre dangereuse, ce qui explique que le bug passe inaperçu.

### Correction / durcissement proposé (iso-sémantique)

Le buffer DOIT rester *stack* quand il l'aurait été sans uninit (un zéro-fill sauté sur une alloca de pile ne coûte rien et reste sain : l'écriture exhaustive recouvre toute la pile garbage avant lecture). Faire **renoncer `uninit_alloc` à poser le flag quand le buffer routerait vers `StackAlloca`**. C'est strictement plus conservateur (on garde un calloc/stack-fill de plus, jamais un de moins) et ça referme la fenêtre :

- Dans `uninit_alloc::detect::decl_array_zero_count` (ou juste avant `flip_uninit_ok`), n'accepter le `ArrayRepeat` que si `decide_array_repeat(value, count, false) != HirAllocStrategy::StackAlloca`. `decide_array_repeat` est `pub(super)` dans `alloc_routing` ; l'exposer en `pub(crate)` (ou un petit prédicat `would_stack_alloc(value, count) -> bool` au même endroit, déjà la SSOT du tier, CONV-007) évite toute duplication de seuil.

Alternative équivalente mais plus risquée (touche l'ordre global, donc à éviter sans justification) : déplacer `uninit_alloc` avant `drop_insertion`. Le commentaire de `pipeline.rs:274-280` justifie sa position après DCE — la garde locale est préférable car elle ne perturbe pas cet invariant.

Ajouter le test manquant : `uninit_ok` sur un payload tier-stack (p.ex. `i32[1000]`, 4000 o) doit **rester** `StackAlloca` (le flag ne doit pas se poser), miroir exact de `uninit_ok_skips_calloc_tier`.

**Sévérité : S1** (fuite mémoire déterministe ; régression de comportement mémoire introduite par une passe annoncée perf-only).

---

## Finding 2 — Lecture uninit possible si la RHS du store peut lever une exception en cours de remplissage  **[S2]**

### Le fait

`block_can_divert` (`local_uses.rs:95`) ne détecte que les *statements* de diversion (`Break`/`Continue`/`Return`/`Throw`, `local_uses.rs:76-82`). Il ne voit pas une exception **propagée depuis un appel** dans la RHS du store. `for_loop_writes_all` accepte donc :

```text
let a : i32[N] = i32[N];
for (idx of 0..N) { a[idx] = peut_throw(idx); }   // throw à idx=k laisse a[k..N] en heap brut
```

À `uninit_ok = true`, le buffer est un `malloc` non initialisé. Si `peut_throw` lève à l'itération `k`, les éléments `k..N` restent des octets heap arbitraires.

### Pourquoi c'est un risque / un bug

Sur le chemin de *unwind*, le buffer est libéré sans que du code utilisateur ne lise jamais `a[k..N]` (le contrôle a quitté la boucle), donc dans le cas nominal il n'y a pas de lecture uninit observable — c'est pourquoi je classe S2 et non S1. Le risque réel est **latent** : si un `catch` en amont capture l'exception et qu'un chemin de nettoyage (destructeur synthétique, `DropArray` au scope englobant) venait à *parcourir* le buffer (p.ex. un tableau d'objets `Shared<T>` où le drop décrémente chaque élément), il décrémenterait des refcounts lus dans des octets non initialisés → corruption / double-free. Aujourd'hui les tableaux concernés sont des scalaires (`i32`), mais rien dans `uninit_alloc` ne restreint l'élément à un type sans drop par élément.

### Correction / durcissement proposé (iso-sémantique)

Rendre la garde explicite plutôt que de dépendre du fait que les éléments soient des scalaires :

- soit rejeter le motif quand la RHS du store n'est pas `is_read_only_expr()` (déjà disponible, `predicates.rs:98`) — refuse tout store dont la valeur peut appeler / throw, conservateur ;
- soit, a minima, rejeter quand le type d'élément du tableau a un drop par élément (refcount / string), pour fermer définitivement le chemin de corruption décrit ci-dessus.

La première option est la plus simple et iso-sémantique (au pire un zéro-fill conservé en plus).

**Sévérité : S2** (pas de lecture uninit dans le cas nominal ; chemin de corruption latent si le type d'élément acquiert un drop par élément).

---

## Finding 3 — `Span::dummy()` en production dans `slot_class` (et littéraux HIR à la main dans les tests)  **[S3]**

### Le fait

Les tests de `slot_class/mod.rs` utilisent `Span::dummy()` — c'est légitime (CONV-024 réserve `dummy` aux tests). En revanche `slot_class` n'a pas de finding `Span::dummy()` en prod : RAS sur cet axe. Le point réel est ailleurs : `slot_class/mod.rs` est à **329 lignes dont ~230 de tests inline** ; le code de prod (~95 lignes) est sain, mais le commentaire de tête `// Predicate for "fits in a single SSA value"…` (`mod.rs:93-94`) est un commentaire orphelin pointant vers une fonction d'un autre crate, sans valeur d'intention.

### Pourquoi c'est un risque / un bug

Aucun risque mémoire. Dette de lisibilité mineure : le commentaire `mod.rs:93-94` décrit un *quoi* situé ailleurs (anti CONV-029, « INTENT et WHY, never the WHAT »).

### Correction / durcissement proposé (iso-sémantique)

Supprimer le commentaire `mod.rs:93-94` (l'information utile est déjà dans le rustdoc de `apply_locals`, `mod.rs:79-84`). Aucune autre action.

**Sévérité : S3** (convention / dette ; aucune incidence fonctionnelle).

---

## Finding 4 — Lacune de tests : aucune couverture de bout en bout de l'interaction `uninit_alloc` × tier *stack* × drop  **[S3]**

### Le fait

Les tests de `uninit_alloc/mod.rs` (`fully_overwriting_loop_flips_flag`, `range_mismatch_keeps_calloc`, `conditional_continue_keeps_calloc`, …) couvrent bien la **détection du motif** (happy path + nombreux cas d'erreur, conformes CONV-033). Mais :

- aucun test ne vérifie l'**interaction avec la stratégie d'alloc** (le cœur du finding 1) ;
- `alloc_routing/tests.rs` teste `uninit_ok=true` uniquement sur un payload déjà *heap* (`count=20_000`), jamais sur un payload tier-*stack* ;
- aucun test ne couvre une RHS de store impure / qui throw (finding 2).

### Pourquoi c'est un risque / un bug

Les deux régressions de sûreté (findings 1 et 2) sont précisément dans l'angle mort des tests existants : la détection est sur-testée, l'**effet mémoire aval** ne l'est pas du tout.

### Correction / durcissement proposé (iso-sémantique)

Ajouter (en plus du test du finding 1) un test exprimant l'invariant de sûreté : pour tout `ArrayRepeat` que `uninit_alloc` flippe, `classify_array_buffer_init` du même init doit renvoyer `Some(_)` (un plan de free existe) — c'est-à-dire « si on saute le fill, le buffer est sur le heap ET libéré ». Cet invariant, testé directement, attrape le finding 1 et toute régression future de l'ordre des passes.

**Sévérité : S3** (dette de test ; mais c'est la dette qui a laissé passer un S1).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne clé | Axe | Sévérité |
|---|---------|-------------------|-----|----------|
| 1 | `uninit_alloc` bascule un tableau stack→heap après que `drop_insertion` a renoncé au free → **fuite mémoire** déterministe (fenêtre 512 o – 32 Kio) | `uninit_alloc/mod.rs:88` + `drop_insertion/handle_stmt.rs:239` + `alloc_routing/strategy.rs:80-86,181-186` + `codegen .../repeat.rs:35` | sûreté mémoire (leak) | **S1** |
| 2 | RHS de store pouvant throw : éléments restants non initialisés ; chemin de corruption latent si l'élément acquiert un drop par élément | `detect.rs:91-106` + `local_uses.rs:76-82` | lecture/usage uninit (latent) | **S2** |
| 3 | Commentaire orphelin décrivant le *quoi* (CONV-029) | `slot_class/mod.rs:93-94` | convention / dette | **S3** |
| 4 | Aucun test de l'effet aval (alloc tier + free) de `uninit_alloc` — angle mort qui a laissé passer le finding 1 | `uninit_alloc/mod.rs` tests + `alloc_routing/tests.rs:94` | lacune de test | **S3** |

**Priorité absolue : finding 1** (corriger la garde dans `uninit_alloc` pour ne jamais flipper un buffer tier-stack, + le test du finding 4 comme filet anti-régression). Findings 2/3/4 sont du durcissement à appliquer dans la foulée.
