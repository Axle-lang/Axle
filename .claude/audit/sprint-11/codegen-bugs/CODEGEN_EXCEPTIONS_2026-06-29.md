# Codegen bugs — Exceptions/unwind

**Date:** 2026-06-29

**Lens:** Deep bug hunt centré *exclusivement* sur le lowering des exceptions
(`hir_codegen/exceptions/`), au-delà du sweep concurrence déjà fait
(`CODEGEN_EXCEPTIONS_CONCURRENCY_2026-06-29.md`, F-01…F-08). On vérifie ici
l'arête exceptionnelle ligne par ligne : est-ce que chaque local vivant est
décrémenté *exactement une fois* sur l'edge d'unwind (ni zéro = fuite, ni
deux = double-free) ; la durée de vie / propriété de la valeur lancée vis-à-vis
du reset d'arène ; la duplication des chemins de rethrow ; l'exactitude du
post-call check ; les try/catch imbriqués ; l'exception qui traverse une
boucle / un return ; l'ordre cleanup vs `finally`. Outillage : lecture des
7 fichiers du scope + les helpers porteurs (`unwind_chain::run`,
`TryScope::store_and_branch`, `emit_cleanups_above_depth`,
`emit_finallies_above_depth`, `call_site_unwind_cleanups`) et les 3 sites
d'appel de `emit_post_call_unwind_check`.

Convention de sévérité : **S1** crash/corruption mémoire certaine ; **S2**
miscompilation / fuite ou UAF sous condition réaliste ; **S3** edge fatal sous
charge ou dette structurelle qui ouvre un canal de divergence. Aucune
modification de code (audit read-only). Les findings dépendant d'une garantie
sema sont marqués **(à confirmer)** avec le pass sema à interroger.

---

## Résumé

Le squelette CFG (slots value/class, dispatch en chaîne `i32 ==`, blocs
`rethrow_bb` / `finally_bb` mintés une fois par site, snapshots de profondeur
`cleanup_depth` / `finally_depth`) est **solide et bien documenté**. J'ai
vérifié positivement que le `finally` s'exécute **exactement une fois** sur
les quatre chemins (fall-through normal, dispatch→catch, rethrow sans match,
`throw`/`return`/`break`/`continue` échappant un corps de catch), y compris en
imbrication, et que la prise de l'exception en SSA *avant* tout `finally`
(`take_exception_into_ssa`) empêche bien un poll parasite d'un appel dans le
`finally`. Le `current_block_is_terminated`-guard est correctement posé partout.

Mais l'arête exceptionnelle a **deux trous mémoire sérieux**, tous deux nés
d'une asymétrie entre la branche *no-try* (qui compense le bypass de la liste
d'instructions) et les branches *in-try* / *direct-throw* (qui ne compensent
pas) :

1. **Fuite des locals possédés du corps `try` quand l'exception est *attrapée*
   localement** — la décrémentation de refcount stampée par sema
   (`call_site_unwind_cleanups`) n'est ré-émise que sur la branche *sans*
   try-scope englobant ; la branche qui route vers le dispatch (exception
   capturée dans la même frame) ne l'émet jamais. (F-01, S2, à confirmer)
2. **Reset d'arène *avant* le re-stash du pointeur d'exception sur le chemin de
   propagation** — si l'analyse d'échappement laisse jamais une valeur lancée
   en tier arène, `__axle_throw` ré-arme un pointeur dans une arène déjà
   réinitialisée → use-after-free traversant la frontière de frame (et la
   frontière FFI quand le callee est natif). (F-02, S1/S2, à confirmer)

S'ajoutent une couverture incertaine des locals sur le `throw` direct
abort (F-03), deux points d'hygiène (F-04, F-05), une responsabilité de
canonicalisation cross-module mal placée dans codegen (`stdlib_exception_name`),
et la duplication verbatim de la queue de propagation (déjà F-03 du sweep
précédent, **toujours présente**, + un SSOT `emit_runtime_stash` non réutilisé).

---

## Findings

### F-01 — Fuite des locals possédés du corps `try` sur l'arête « exception attrapée » (S2, à confirmer)

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs:86-100` (branche *in-try*)
- `crates/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs:101-126` + `:172-191` (branche *no-try* qui, elle, compense)
- `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs:39-68` (throw direct in-scope, même trou)

**Mécanique.** Le commentaire de la branche *no-try* l'énonce noir sur blanc
(`post_call_check.rs:108-117`) : l'edge d'unwind *synthétisé* par codegen
**court-circuite la liste d'instructions HIR**, donc sans ré-émettre les
décrémentations stampées « chaque local possédé de la frame fuit ». Elle appelle
donc `emit_call_site_unwind_cleanups(cg, call_id)` (`:117`) qui relit
`HirProgram::call_site_unwind_cleanups[call_id]` et ré-abaisse les `dec` en ordre
LIFO (`:172-191`).

La branche *in-try* (`:86-100`) court-circuite **exactement de la même façon** la
fin du corps `try` (elle saute en `store_and_branch` → `dispatch_bb`), mais
n'exécute *que* :

```
cg.emit_finallies_above_depth(scope.finally_depth)?;   // finally des constructs internes abandonnés
cg.emit_cleanups_above_depth(scope.cleanup_depth)?;    // Cleanup-stack : synchronized / defers-as-cleanup
scope.store_and_branch(cg, ptr_val, class_val)?;
```

`emit_cleanups_above_depth` (`ctx/cleanup_chain.rs:44-69`) ne parcourt que le
`cleanup_stack` (verrous `synchronized`, cf. sa doc) — **pas** la liste sema
`call_site_unwind_cleanups`, qui est le véhicule des `dec` de refcount des locals
possédés. Et le paramètre `call_id` reçu par `emit_post_call_unwind_check`
**n'est consommé que dans la branche `else`** (no-try) : sur la branche *in-try*
il est ignoré. Donc lorsqu'un appel dans un corps `try` lève, que l'exception est
routée vers le dispatch de ce même `try` et **attrapée** (catch local), les locals
possédés déclarés dans le corps `try` avant l'appel ne sont **jamais
décrémentés** : leur `dec` de fin-de-bloc est sauté par le branchement vers
`dispatch_bb`, et le merge `catch → exit_bb` reprend *après* tout le try/catch,
hors de leur portée. → **fuite** (refcount jamais retombé à 0) pour les tiers
heap-owned / shared. Pour le tier arène c'est un no-op (libéré au reset), d'où un
bug silencieux dépendant du tier.

Le `throw` direct in-scope (`throw.rs:39-68`) a le même trou : même séquence
`emit_finallies_above_depth` + `emit_cleanups_above_depth` + `store_and_branch`,
aucune ré-émission des `dec` des locals du corps `try`.

```axle
try {
    own p = new Heavy();    // local possédé, tier heap
    mayThrow();             // lève X
} catch e : X { ... }       // attrapé ici → p.dec jamais émis → fuite
```

**Subtilité du fix (pourquoi ce n'est pas « appeler le helper aussi »).** On ne
peut pas simplement appeler `emit_call_site_unwind_cleanups(cg, call_id)` sur la
branche *in-try* : cette liste contient *tous* les locals vivants au site
d'appel, y compris ceux déclarés **hors** du `try`. Comme l'exception est
attrapée *dans cette frame*, les locals externes seront décrémentés normalement
à la sortie de fonction ; les ré-émettre ici provoquerait un **double-free**. Il
faut un sous-ensemble *borné par profondeur* — l'analogue de
`emit_cleanups_above_depth` mais pour les locals possédés stampés (ceux entre
l'entrée du try-scope et le site d'appel). C'est une vraie lacune de conception,
pas un oubli d'une ligne.

**(à confirmer)** auprès de `SEMA_DROP_INSERTION_REFCOUNT` : si `drop_insertion`
relève déjà les `dec` des locals du corps `try` au merge `exit_bb` (peu probable
vu que la branche *no-try* a dû être compensée explicitement), alors pas de
fuite. L'asymétrie visible — `call_id` ignoré sur une branche, consommé sur
l'autre — est le signal fort que la branche *in-try* a été oubliée.

**Fix proposé.** Stamper côté sema, par site d'appel/throw, **deux** listes :
les `dec` *internes au try* (à rejouer sur l'edge attrapé) et les `dec`
*propagés* (liste actuelle, branche no-try). Sur la branche in-try, rejouer la
liste interne via un `emit_owned_decs_above_depth(scope.cleanup_depth)`-équivalent.

---

### F-02 — Reset d'arène avant le re-stash de l'exception : UAF potentiel sur la propagation (S1/S2, à confirmer)

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/ctx/cleanup/unwind_chain.rs:30-37` (`run` : … puis `emit_arena_reset_if_used`)
- `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs:86` puis `:102` / `:187-188`
- `crates/axle_codegen/src/hir_codegen/exceptions/unwind.rs:77` puis `:79-85` (`emit_unwind_propagation`)
- `crates/axle_codegen/src/hir_codegen/exceptions/unwind.rs:122` puis `:124-130` (`rethrow_exception`)

**Mécanique.** `unwind_chain::run` termine par `emit_arena_reset_if_used(cg)`
(`unwind_chain.rs:36`). Sur les trois chemins de propagation, l'ordre émis est :

```
unwind_chain::run(cg)?;     // … → reset de l'arène de CETTE frame
RuntimeCall(__axle_throw)    // ré-arme (ptr, class_id) dans le thread-local
    .arg_ptr(value)…         //   ↑ value a été calculé AVANT le reset
emit_unwind_terminator(cg)?; // return undef (ou unhandled+unreachable en main)
```

`value` est le pointeur de l'objet exception, calculé par
`cg.lower_expr(throw.value)` (`throw.rs:24`) ou pris en SSA depuis le
thread-local (`take_exception_into_ssa`). **Si l'objet exception réside dans
l'arène de la frame courante**, le `reset` invalide sa mémoire *avant* que
`__axle_throw` ne ré-arme le pointeur, et avant que le poll du caller ne le
relise (`take_exception` → bind dans `catch e`). → le caller lit un objet dans
une arène réinitialisée (réutilisable) : **use-after-free**. Quand le callee est
une fonction `#[axle_native]` (Rust) qui a stashé via `axle_native_throw`, l'UAF
traverse en plus la frontière FFI.

Pour `main`, même classe : `emit_unwind_terminator` appelle
`UNHANDLED_EXCEPTION` qui (cf. doc runtime) *imprime le message puis free
l'arène* ; or `run` a déjà reset l'arène et le message d'exception y vit →
impression depuis une arène réinitialisée.

**Pourquoi (à confirmer) et pas S1 ferme.** L'innocuité repose entièrement sur
l'analyse d'échappement : une valeur lancée **s'échappe** de la fonction (elle se
propage au caller), donc `hir_passes::escape` *devrait* la router en heap/shared,
jamais en arène. Si c'est garanti, F-02 est inerte. Le risque est une faille de
ce contrat : un objet construit puis lancé dont l'échappement n'est pas modélisé
par le `throw` (p.ex. l'opérande est une variable locale déjà allouée arène, ou
un objet d'un type non-classe). À vérifier impérativement auprès de
`SEMA_ESCAPE_ARENA_ANALYSIS_2026-06-29.md` : *« tout opérande de `throw` (et tout
sous-objet atteignable) est-il forcé hors tier arène ? »*. Tant que ce n'est pas
prouvé, l'ordre `reset → restash` est un hazard latent.

**Fix défensif (indépendant de l'analyse).** Ré-stasher l'exception **avant**
`emit_arena_reset_if_used` (réordonner `run` pour que l'arène soit la *dernière*
étape *après* que la valeur a quitté l'arène), ou exclure explicitement l'objet
exception du reset. Au minimum, documenter l'invariant « throw operand ∉ arène »
au point de reset.

---

### F-03 — Couverture des locals possédés sur le `throw` direct abort (S3, à confirmer)

**Fichier :** `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs:71-103`.

Sur le chemin abort d'un `throw` direct (aucun try-scope), le code exécute
`emit_finallies_above_depth(0)` puis `unwind_chain::run(cg)` puis
`emit_runtime_throw`. Or `unwind_chain::run` ne fait que
`flush_pending_defers` + `emit_pending_cleanups` (= `emit_cleanups_above_depth(0)`,
le `cleanup_stack`) + `emit_owned_ffi_string_frees` + `arena_reset`. La liste
sema `call_site_unwind_cleanups` n'est **pas** rejouée (elle est indexée par
*call id*, et un `throw` n'est pas un call). Si les `dec` de refcount des locals
possédés vivants au point de `throw` ne sont **pas** portés par le `cleanup_stack`
mais bien par les instructions HIR stampées (comme le suggère fortement la
branche no-try du post-call check), alors un `throw` direct qui quitte la fonction
fuit ces locals (leurs `dec` de fin-de-scope sont sautés par le terminator).

**(à confirmer)** : où vivent les `dec` des locals possédés pour un `throw`
direct ? Si `drop_insertion` les place dans le flux d'instructions *avant* le
`throw` (comme pour un `return`), pas de fuite. Si codegen est censé les émettre
au terminator (comme pour le post-call edge), c'est le même trou que F-01.
Cohérent à instruire avec F-01.

---

### F-04 — Binding du catch laissé dans `state.bindings.locals` après le handler (S3, hygiène)

**Fichier :** `crates/axle_codegen/src/hir_codegen/exceptions/dispatch.rs:191-194`.

`emit_catch_handlers` insère `catch.variable.0 → LocalSlot::Alloca(var_alloca)`
dans la table des locals et ne la retire jamais après le corps du handler. Comme
les `LocalId` sont uniques par fonction (sema), l'effet pratique est nul
aujourd'hui. Mais c'est une bombe à retardement si un futur pass itère les
locals vivants pour un nettoyage de fin de scope (la variable `e` n'a aucun
sens hors du handler, et son alloca pointe vers le slot d'exception déjà
propagé/réutilisé). Recommandation : pop du binding à la fin de chaque handler,
symétriquement à l'insert.

---

### F-05 — Double-ownership du positionnement de `rethrow_bb` (S3, fragilité)

**Fichiers :** `dispatch.rs:58-64` (cas `catches.is_empty()`) et `dispatch.rs:149`
(`emit_rethrow_tail`).

Quand il n'y a pas de catch, `emit_dispatch_chain` branche vers `rethrow_bb`,
**positionne le builder dessus** (`:62`) et `return`. Puis `emit_rethrow_tail`
re-positionne sur `rethrow_bb` (`:149`) et émet le corps. Deux fonctions
co-possèdent donc le contrat « qui positionne / qui termine `rethrow_bb` ». Ça
marche (aucun double terminator : `emit_dispatch_chain` ne termine pas le bloc),
mais le contrat est implicite et fragile — un futur refacteur qui terminerait le
bloc dans l'un casserait l'autre silencieusement. À expliciter : laisser
`emit_rethrow_tail` seul maître du positionnement de `rethrow_bb`, et ne pas
re-positionner dans la branche vide de `emit_dispatch_chain`.

---

### Vérifications positives (non-bugs confirmés)

- **`finally` exactement une fois** sur les 4 chemins, y compris imbriqué et
  `throw` échappant un catch : `finally_depth` est snapshoté **après** le push du
  `finally` du construct (`try_catch.rs:28-32` puis `emit_try_body_with_scope`
  snapshot `current_finally_depth()`), donc `emit_finallies_above_depth(scope
  .finally_depth)` est un no-op pour le `finally` *propre* du try (qui passe par
  `finally_bb` / la queue rethrow), et ne tire que les `finally` des constructs
  internes abandonnés. Le `finally_stack` est poppé (`try_catch.rs:38-40`) *avant*
  l'émission inline (rethrow tail + `finally_bb`) → un `throw`/`return` dans le
  `finally` se propage au construct **externe**, pas de ré-entrée. Vérifié sur :
  throw direct in-scope, poll post-call in-scope, rethrow sans match avec try
  externe, throw depuis un corps de catch (avec/ sans try externe).
- **Anti-poll-parasite** : `take_exception_into_ssa` lit la classe
  (non-clearing) puis `TAKE_EXCEPTION` (clearing) **avant** tout `finally`
  (`post_call_check.rs:85`), donc un appel dans un `finally` poll propre. Correct.
- **`branch_if_live` / `current_block_is_terminated`** posés sur tous les
  fall-through ; pas de double terminator détecté.
- **Pas de `.unwrap()` / `panic!` / `Span::dummy()`** dans le scope (CONV-021/023/024
  respectés ; `layout.finally_bb.unwrap_or(...)` est un `Option::unwrap_or`, pas un
  panic). Le cas « operand non-pointeur » et « catch non-classe » remontent un
  `internal_err` typé (`throw.rs:31-35`, `dispatch.rs:80-82`) — conforme.

---

## Responsabilités mal placées

### R-01 — `stdlib_exception_name` re-dérive un fait en codegen (CONV-001 adjacent)

**Fichier :** `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs:108-129`.

`fn stdlib_exception_name(&ProgramCodegen, &HirType) -> Option<String>` épluche
récursivement `HirType` (Heap*/Borrow/ArenaRef/Nullable), consulte
`cg.hir.stdlib_exception_classes` puis `cg.hir.types[id]` pour décider *(a)* si la
valeur lancée est une classe d'exception stdlib et *(b)* extraire son nom. C'est
exactement la signature que CONV-001 proscrit (`fn(&Hir…) -> Option<…>` qui
dérive un fait de la forme HIR), transposée à `HirType`. La décision
« ce throw doit passer par `axle_native_throw(name)` plutôt que `__axle_throw(id)` »
et le `name` lui-même devraient être **stampés par sema sur `HirThrowStmt`** (à
côté de `thrown_class`), pas recalculés par codegen à chaque `throw`. Risque de
divergence : si la définition de « classe d'exception stdlib » évolue côté sema,
codegen la re-dérive avec sa propre logique d'épluchage.

**Fix :** ajouter `HirThrowStmt::native_throw_name: Option<String>` (ou un
`StringId`), stampé par `stmt::exceptions::throw_stmt` ; codegen lit le champ.

### R-02 — `peel_class_id` des types de catch recalculé dans le dispatch

**Fichier :** `crates/axle_codegen/src/hir_codegen/exceptions/dispatch.rs:79-82`.

La fermeture sous-classe (`catch_closure`) est bien stampée par sema et lue
(bien). Mais l'*id graine* de chaque clause est obtenu par
`ty.peel_class_id().map(|t| t.0)` côté codegen, avec une branche d'erreur interne
si le type n'est pas une classe. Sema a déjà validé la non-classe en amont
(commentaire `:75-77`) ; l'id résolu pourrait être stampé sur `HirCatchClause`
(p.ex. `expected_ids: Vec<TypeId>`) pour que codegen ne fasse que lire.
Priorité basse (le peel est total et déterministe), mais c'est un micro-canal de
re-dérivation.

### R-03 — `call_id` consommé asymétriquement

**Fichier :** `crates/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs:86-126`.

Le `call_id` (qui *est* fourni de manière fiable par les 3 sites d'appel —
`calls.rs:153`, `heap.rs:131`, `heap.rs:257`) n'est utilisé que dans la branche
no-try. Le partage de la responsabilité « libérer les locals de la frame » entre
*sema-stamp* (liste par call) et *edges codegen* est incohérent : un seul des deux
edges qui bypassent la liste d'instructions consomme le stamp. C'est la cause
racine matérielle de F-01 ; à traiter ensemble.

---

## Doublons

### D-01 — Queue de propagation verbatim (rappel F-03 du sweep précédent, **toujours présente**)

**Fichiers :**
- `unwind.rs:72-87` (`emit_unwind_propagation`)
- `unwind.rs:103-132` (`rethrow_exception`, branche propagation `:122-131`)
- `throw.rs:161-176` (`emit_runtime_stash`, le SSOT existant pour l'appel `__axle_throw`)

Les deux sites de `unwind.rs` réémettent **mot pour mot** la séquence
`unwind_chain::run` → `RuntimeCall(symbol::THROW).arg_ptr(value).arg(class_id)` →
`emit_unwind_terminator`. Pire : `emit_runtime_stash` (`throw.rs:161`) est *déjà*
le single-source-of-truth pour l'appel `__axle_throw`, mais les deux sites
`unwind.rs` le **réimplémentent inline** au lieu de l'appeler — uniquement parce
qu'ils tiennent un `IntValue<'ctx>` (classe déjà en SSA) alors que
`emit_runtime_stash` prend un `Option<u32>`. Trois copies de l'appel
`__axle_throw` au total (`throw.rs:168`, `unwind.rs:79`, `unwind.rs:124`).

**Risque de divergence** (la raison d'être de ce sweep) : le jour où le re-stash
doit changer (ajout d'une fence, clear d'un slot, réordonnancement vs le reset
d'arène de **F-02**), il faut le faire en 3 endroits ; en rater un = miscompile
silencieuse.

**Fix :** généraliser `emit_runtime_stash` pour accepter un `IntValue<'ctx>`
(p.ex. `emit_runtime_stash_ssa(cg, value, class_id: IntValue)`), et router les
trois chemins par lui. Idéalement extraire aussi
`restash_then_terminate(cg, value, class_id)` = `unwind_chain::run` +
`emit_runtime_stash_ssa` + `emit_unwind_terminator`, partagé par
`emit_unwind_propagation` et la branche propagation de `rethrow_exception`
(qui deviennent alors un one-liner chacun). Note : `unwind_chain::run` est, lui,
déjà correctement consolidé (SSOT de la chaîne de cleanup) — bon précédent.

### D-02 — Corps de `finally` abaissé jusqu'à 3× (structurel, par conception)

Le corps `F` est abaissé via `dispatch_stmt::lower_block(fb)` en : (1) inline dans
`emit_rethrow_tail` (`dispatch.rs:151`), (2) `finally_bb` (`try_catch.rs:50`),
(3) inline à chaque sortie abrupte (`emit_finallies_above_depth`). C'est inhérent
au modèle polling sans funclets (impossible de partager un bloc `finally` unique
sans phi/landingpad). Les trois passent au moins par le même point d'entrée de
lowering (`lower_block(fb)`), donc le risque est borné. **Pas un bug** — noté
comme surface de duplication à garder en tête (un `finally` volumineux gonfle
l'IR ; tout effet de bord non-idempotent dans `F` est correct *seulement* parce
que chaque copie s'exécute sur un chemin mutuellement exclusif).

### D-03 — `LL_THROW_CALL` réutilisé pour 5 appels runtime distincts (rappel F-04 du sweep précédent)

`labels::LL_THROW_CALL` sert de nom de site pour `HAS_EXCEPTION`,
`CURRENT_EXCEPTION_CLASS_ID`, `TAKE_EXCEPTION`, `THROW`, `UNHANDLED_EXCEPTION`
(`post_call_check.rs:56,156,163`, `throw.rs:154,174`, `unwind.rs:45,85,130`).
Déjà relevé (F-04) ; non ré-instruit ici, mais toujours d'actualité — labels
distincts amélioreraient la lisibilité de l'IR d'unwind (et la CSE/cache par bloc
que `try_layout.rs:27-32` prend soin de préserver ailleurs).

---

## Synthèse priorisée

| # | Sévérité | Titre | Action | Bloque ? |
|---|---|---|---|---|
| **F-02** | S1/S2 (à confirmer) | Reset d'arène avant re-stash → UAF de l'exception sur la propagation | Vérifier `SEMA_ESCAPE_ARENA` que tout opérande `throw` est hors arène ; sinon réordonner `unwind_chain::run` (arène en dernier) | Oui si l'analyse d'échappement a une faille |
| **F-01** | S2 (à confirmer) | Locals possédés du corps `try` fuités quand l'exception est attrapée localement | Stamp sema d'une liste de `dec` *internes au try* + rejeu borné-profondeur sur la branche in-try (et le throw direct in-scope) | Oui si `drop_insertion` ne relève pas les `dec` au merge |
| **F-03** | S3 (à confirmer) | Couverture des locals sur le `throw` direct abort | Instruire avec F-01 : confirmer où vivent les `dec` pour un `throw` | — |
| **D-01** | S3 | Queue de propagation verbatim ×3 + SSOT `emit_runtime_stash` non réutilisé | Généraliser `emit_runtime_stash` en `IntValue` ; extraire `restash_then_terminate` | — |
| **R-01** | S3 | `stdlib_exception_name` re-dérive un fait (nom + is-stdlib) en codegen | Stamp `native_throw_name` sur `HirThrowStmt` | — |
| **R-03** | — | `call_id` consommé asymétriquement (cause racine F-01) | Traiter avec F-01 | — |
| **F-05** | S3 | Double-ownership du positionnement de `rethrow_bb` | `emit_rethrow_tail` seul maître du positionnement | — |
| **F-04** | S3 | Binding catch laissé dans `locals` | Pop symétrique en fin de handler | — |
| **R-02** | bas | `peel_class_id` des catch recalculé | Stamp `expected_ids` sur `HirCatchClause` | — |
| **D-02** | bas | `finally` abaissé ×3 (structurel) | Aucune (limitation modèle polling) | — |
| **D-03** | bas | `LL_THROW_CALL` réutilisé (rappel F-04 sweep concurrence) | Labels distincts | — |

**Ordre d'attaque recommandé.** D'abord **F-02** (potentiel UAF, le plus grave) :
c'est une simple question à poser à l'analyse d'échappement, et si la réponse
n'est pas un *oui* ferme, réordonner le reset d'arène est un fix défensif peu
coûteux. Ensuite **F-01/F-03/R-03** ensemble (même cause racine : l'arête
exceptionnelle qui court-circuite la liste d'instructions n'est compensée que sur
une des trois branches). Puis la consolidation **D-01** (qui devient *plus*
urgente après F-02, puisque le réordonnancement du re-stash devra se faire en un
seul endroit). Le reste est de l'hygiène.
