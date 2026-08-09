# Axle — open-work ledger

Single source of truth for work still open across the compiler.
Closed items live in `git log`. Consolidates the seven
previously-scattered audit / roadmap docs.

---

## Comment ce ledger est organisé

> Le travail est **physiquement regroupé par catégorie** (Parties A–G), puis par
> sévérité à l'intérieur. **Les numéros `§N.M` sont des identifiants stables** :
> ils ne suivent plus l'ordre du document mais restent le point d'ancrage de
> toutes les références croisées (`§3.4`, `§6.3`, …) — chercher « §N.M » mène
> toujours au bon bloc.

**Catégories** — A 🐛 Bugs & correction · B ✨ Features · C ⚡ Perf ·
D 🔧 Refactor/maintenance · E 🛠️ Tooling/infra · F 📚 Docs · G 📌 Reference.

**Sévérité** — 🔴 Critique (UAF / double-free / fuite mémoire / miscompile) ·
🟠 Haute (crash, lacune de correction à impact réel, refactor *soundness-critical*) ·
🟡 Moyenne (lacune fonctionnelle, dispatch manquant, perf, maintenabilité) ·
🟢 Basse (cosmétique, nettoyage opportuniste).

### Sommaire (numéros = identifiants stables, non séquentiels)

- **A — Bugs & correction** 🐛 : §0.-3 éléments d'un `string[]` jamais libérés 🔴 ·
  §0.-2 `put` jette la clé possédée 🔴 · §0.-1 `&GLOBAL` (reliquat) 🟡 ·
  §0 teardown UAF/leak 🔴 · §2 open runtime bugs 🔴→🟡 · §4.1 handles lifecycle
- **B — Features** ✨ : §3 native→Axle · §5 sema · §6.1 LLVM-EH · §8 SIMD · §11.2 stdlib modules · §19 multi-crate · §15.1/15.4/15.5/15.6 chantiers stratégiques
- **C — Perf** ⚡ : §6.2 sema→HIR · §6.3 LLVM metadata · §6.4 codegen perf · §6.5 emission shape · §5.8 scalar-opt · §15.9 perf catalogue
- **D — Refactor/maintenance** 🔧 : §10 maintenance refactors · §4.2 `with_or_*` · §6.6 other codegen · §6.7 deferred · §15.7 LSP taxonomy · §15.8 sema↔codegen contract
- **E — Tooling/infra** 🛠️ : §7 LSP Phase 5 · §9 CLI · §16 testing infra · §15.2 incremental build · §15.3 fuzzing · §18 benchmarks
- **F — Docs** 📚 : §17 documentation debt
- **G — Reference** 📌 : §1 context · §11.1/11.3/11.4 conventions & decisions · §12 checklist · §13 invariants · §14 tripwires · §0.2 reliquat · helpers · hiérarchie d'exceptions

---

## A. Bugs & correction 🐛

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

### 0.0.5. `println` d'un `string | null` imprime le pointeur 🟡

`Console::println(l.get(0))` sur un `ArrayList<string>` — donc sur un
`string | null` — affiche une adresse (`60412680`) au lieu de la chaîne ou de
`null`. Reproduit sans aucun tri ni conteneur exotique : deux `add`, un `get`,
un `println`. Le nullable n'est pas déballé avant l'impression, et rien ne le
signale — ni erreur, ni warning.

Trouvé en vérifiant à la main que le tri d'une `ArrayList<string>` ne
double-free pas (il ne le fait pas : somme de contrôle 3600 exacte). Deux
issues plausibles : imprimer `null` / la chaîne selon l'état, ou refuser
`println(T | null)` avec un E0xxx et exiger un `?? ""` ou un guard. La
seconde est cohérente avec la non-silence du modèle d'erreur.

### 0.-2. `put` / `add` jettent la clé possédée sans la libérer 🔴 — OUVERT, et non corrigeable côté callee

`put(key : K)` / `add(value : T)` prennent possession de leur argument, et les
chemins doublon retournent sans le stocker **ni** le libérer. Mesuré au `-O2` sur
un conteneur ne contenant qu'**une** entrée : **17,3 Mo de RSS à 500 000
écrasements contre 1,8 Mo à 1 000** ; 17,0 Mo pour 500 000 `add` doublons.

**La propriété n'est pas annotée, elle est inférée** : le paramètre est déclaré
`Borrowed`, et c'est le store du chemin d'insertion qui estampille
`container_move = Consumes` dessus à l'instanciation ; le site d'appel consomme
la liaison de l'appelant sur `ownership == Owned || container_move == Consumes`
(`hir_checks/ownership/flow/diagnostics.rs`). L'inférence est **dirigée par le
type**, donc `HashSet<i64>.add` ne consomme rien — écrire `own value : T`
consommerait inconditionnellement et interdirait de réutiliser une clé entière
après l'appel. L'annotation serait donc un recul, pas un fix.

**Deux tentatives de fix ont été écrites, mesurées, et retirées — les deux
produisent un use-after-free :**

1. **stocker la clé** sur le chemin doublon (`self.keys[slot] = key`), pour
   déclencher le reclaim per-slot que le compilateur insère devant un store
   d'élément possédé ;
2. **`__release(key)`**, un builtin `__`-préfixé réécrit par sema en la
   libération que le type concret de `K` impose.

Les deux ferment la fuite (17,3 → 1,7 Mo, plat) et les deux cassent ceci :

```axle
let a : string = pool[0];  m.put(a, 1);
let b : string = pool[0];  m.put(b, 2);   // écrasement → libère le pointeur
pool[0].length                            // ← mémoire libérée
```
Sortie 1 avec l'un ou l'autre fix, 0 sans. **`hashmap_string.axle` (bench publié)
a exactement cette forme** — 500 000 `put` de handles mutualisés sur 200 000 clés,
donc ~300 000 écrasements — et n'affichait le bon checksum que par chance.

**Cause racine, et elle est structurelle :** `container_move = Consumes` consomme
une **liaison**, pas une **valeur**. `pool[0]` est un slot de tableau, pas une
liaison ; E0501 ne le voit pas, et le pointeur y reste après le `put`. Le callee
**ne peut pas savoir** si la source de l'appelant était aliasée, donc il ne peut
pas libérer — quelle que soit la primitive qu'on lui donne. Le côté sûr est la
fuite, et c'est l'état actuel.

Ce qui fermerait vraiment le problème, par ordre de coût croissant :

- **un refcount dans l'en-tête de string.** L'en-tête existe déjà (longueur à
  `ptr - 8`, et `axle_string_free` y lit un tag de longueur statique pour ne rien
  faire sur un littéral) — c'est un champ à élargir, pas une structure à
  concevoir. Le pool tient une ref, la map en tient une, le doublon jeté
  décrémente : ni fuite ni UAF, sans aucune analyse. Coût : un inc par store, un
  dec par abandon.
- **une copie profonde à l'entrée** (`put` copie la clé), ce que Rust impose par
  le type. Coût : une allocation par insertion — mesuré, c'est le bench
  `hashmap_string_owned` (269 ms contre 90 ms pour la version qui emprunte).
- ~~une obligation de drop vérifiée sur le paramètre~~ : rendrait la fuite
  détectable mais **pas** la libération possible, puisque le callee reste
  incapable de savoir si la source était aliasée. Insuffisant seul.

### 0.-3. Les éléments d'un `string[]` local — CORRIGÉ

Fermé par `fix(sema): a local string[] that owns its payloads now frees them`.
`classify_array_element` rendait `StringElemOwnership::Borrowed` pour tout tableau
local, donc le `FreeArray` de fin de portée libérait le buffer de pointeurs sans
parcourir les chaînes : **4,8 Mo de RSS à 100 × 1 000 chaînes contre 157,9 Mo à
5 000 × 1 000** (au `-O0`). Après fix : **~1,8 Mo, plat quel que soit le nombre
d'itérations**.

La marche sensible à la position que cette entrée annonçait comme « tout le
travail restant » **existait déjà** : le disqualifieur de
`hir_analyses::ffi_string_ownership` répond à la même question pour un `string`
scalaire. Deux propriétés l'ont rendue réutilisable telle quelle —
`collect_local_reads` remonte déjà le local du tableau à travers une lecture
d'élément (`m.put(keys[i], v)` nomme `keys`), et la règle « argument local nu »
du bras `Call` est le seul endroit où les deux sortes de candidats doivent
différer. La nouvelle passe (`ffi_string_ownership::array_elems`) vit dans la même
famille de modules et appelle ces helpers directement : pas de seconde copie
d'une logique d'échappement leak-critique.

Un tableau possède ses payloads quand **quatre** conditions tiennent, et toute
condition non prouvée laisse le cleanup tel que `drop_insertion` l'a émis — donc
**fuite**, la direction sûre :

0. **cette portée a alloué le buffer** (`malloc<string>(n)`, jamais un alias,
   jamais `string[N](v)` dont les slots aliasent un seul payload) ;
1. chaque store est un producteur frais ou un littéral, **et sa propre valeur
   est jetée** — donc en position d'instruction. Une affectation est une
   expression, et sa valeur est le pointeur qu'elle vient de garer dans le
   slot : `fn f() : string { let pool = malloc<string>(4); pool[0] =
   I64::toString(n) }` rend à l'appelant le payload même que le walk de fin de
   portée s'apprête à libérer. Mesuré : la chaîne retournée relit `'9'` après
   64 allocations de même taille. Garde :
   `memory/string_array_tail_store_value_not_freed.axle` ;
2. le tableau lui-même n'est jamais cédé — toute apparition qui n'est pas un
   receveur d'index ;
3. aucune lecture d'élément n'atteint une position retenante, **y compris être
   liée à un local `string`**.

La clause de liaison de (3) n'est pas théorique : sans elle, **7 samples du corpus
ont crashé**. Le `__rehashInto` d'un conteneur lie `let oldKeys : string[] =
self.keys`, **déplace** chaque payload vers la nouvelle table via
`let value : string = oldKeys[i]`, et libère l'ancien buffer nu. Le payload
blanchi derrière un second nom, une marche qui cherche des lectures de `oldKeys`
ne voit rien à objecter — et le walk per-slot libérait alors toutes les clés que
la nouvelle table possédait. C'est le **type de la liaison** qui distingue ça
d'une lecture ordinaire, donc `let n : i32 = arr[i].length` garde le tableau
libérable : une règle qui traiterait toute lecture d'élément comme un échappement
laisserait fuir tous les programmes réels.

Gardes : `owned_string_elems_ir.rs` épingle la décision **sur le HIR**, là où c'en
est une (dans le module le walk est une
boucle d'`axle_string_free` indiscernable de celle du destructeur d'un conteneur
du même programme), avec sa moitié de contrôle
(`memory/string_array_moved_into_map_not_freed.axle`, deux orthographes du
déplacement : élément passé directement, et élément blanchi par une liaison).
Retirer la clause de liaison fait crasher ce sample ; tout disqualifier fait
rougir la moitié possédante. La condition 0 est de la défense en profondeur —
aucune forme atteignable aujourd'hui n'échoue sans elle, et le module le dit pour
que son absence de test ne se lise pas comme « morte ».

### 0.-1. `&arr[i]` rend l'adresse d'une **copie** — CORRIGÉ

Fermé par `sema+codegen: the address of a place is the place, not a copy of it`.
`assignment::addr_of` ne connaissait que `Local` et `Param` ; les projections
(`Index`, `Field`, `Deref`) tombaient dans le repli qui évalue l'opérande et
spille sa *valeur*. Elles passent maintenant par les mêmes résolveurs de place
que le chemin d'écriture (`mem::compute_index_gep`, le GEP de champ), donc `&p`
et un store vers `p` nomment un seul emplacement par construction.

Gardes qui le maintiennent fermé (chacune vérifiée rouge sans le fix) :
`tests/samples/compile_pass/unsafe/addr_of_index_is_the_element.axle` (sortie 1
avant, sur le receveur `i8[]` **et** sur le receveur `ptr<i8>`),
`unsafe/addr_of_field_is_the_field.axle` (couvre `&obj.f` et `&*p`), et le
corpus de run à travers les deux ponts `memcpy` de `core/bytes.axle`, dont le
contournement est retiré (`putStr` / `putStrLen` écrivent dans
`&buffer[offset]` ; 14 `inttoptr` + 8 `ptrtoint` → 0 dans le module
pré-optimiseur d'un programme `jsonEscapeString`).

**Note sur `&GLOBAL`, déposée ici à tort et retirée.** L'entrée annonçait un
reliquat 🟡 : `&GLOBAL` tomberait dans le repli et rendrait l'adresse d'une copie,
à fermer en ajoutant une variante `HirLValue::Global` des deux côtés. C'était une
déduction depuis l'absence de cette variante, sans vérifier ce qu'est un global.
Le code le dit : `HirGlobal { id, name, ty, init : HirConstValue, span }` — un
global **est** une constante de compilation, et `expr/leaves/globals.rs::load_global`
matérialise cette constante *inline* à chaque usage. Il n'y a aucun stockage
module-level, donc aucune adresse de global à rendre : spiller la valeur dans un
temporaire est la seule chose que `&GLOBAL` peut signifier, et c'est exactement ce
que fait `&42` par conception. **Pas un défaut, rien à corriger.** Un diagnostic
pour `&<constante>` serait une demande de feature distincte, pas ce défaut-ci.

### 0.0. Sprint-09 kernel-L0 refonte — archivé

La refonte « mécanique générique en couche L0 » est livrée et verte (le
scheduler `axle_sema_kernel` + les point-fixes `dataflow`, le
`axle_codegen_kernel` `FnBuilder`/`Diamond`/`IrError`, la migration
`cg.mcg.builder.build_*` → `cg.ir().*` verrouillée par
`check_no_burst_builder.sh`, le `HirIfStmt::else_arm` rendant l'état illégal
non-représentable, et le double-free d'héritage gardé par
`tests/samples/compile_pass/memory/inherited_owned_field_freed_once.axle`) —
les étapes closes vivent dans `git log`. Ce qui survit est du résiduel ouvert :

- **Async mid-suspend cancel leaks a heap-owned frame field** 🟡 — `axle_future_cancel`
  (`teardown_coro_frame`) frees only `string` frame fields; an owned object /
  `Shared<T>` / `T[]` still live at cancel leaks. Needs generalised codegen
  (`coro_create.rs` + `teardown_coro_frame`).

- **ÉTAPE 7 — plancher partagé `hir_shared` + kernel L0 grossi** 🟠 (audit archi
  4 agents ; plan `~/.claude/plans/concurrent-plotting-puppy.md`). La moitié
  _passes_ de sema n'avait aucun carrier partagé → le resolver ownership était
  cloné/couplé de côté (drift double-free silencieux). **Bloc 1a EN COURS** :
  - ✅ `hir_shared/ownership_facts.rs` `OwnershipFacts` (resolve + retains_arg
    (+async/ctor)) créé ; `ffi_string_ownership` **ne clone plus** (le blanket
    `Method→true` reste en policy locale visible) — commit `refactor(sema): shared
    OwnershipFacts…`.
  - ✅ `escape` + `drop_insertion` lisent `OwnershipFacts` (4 maps threadées → 1
    ref ; free-fns `build_lookup_tables`/`resolve_call_fid`/`callee_retains_arg*`
    + alias supprimés) — commit `refactor(sema): escape + drop_insertion read…`.
  - ✅ **Bloc 1b** `hir_shared::string_facts::call_returns_owned_string` : le
    prédicat owned-string-producer unifié (Method-aware) entre `returns_owned_string`
    et `ffi_string_ownership` — ferme la divergence T6 (fuite 95 Mo mesurée sur
    `fn conv(n){ return I64::toString(n); }` en boucle) — commit `fix(memory): unify
    the owned-string producer predicate`.
  - ✅ **Bloc 2** kernel L0 `dataflow` : `grow_fixpoint` (re-scan monotone, adopté
    par `returns_owned_string`) + `propagate` (worklist BFS, adopté par `may_throw`) —
    les point-fixes hand-rollés supprimés, sema appelle le kernel.
  - ✅ **Bloc 3 (partiel)** `hir_shared::local_collect::collect_local_reads` : retire
    les collecteurs `HirVisit` bespoke de read-set (`ffi`/`drop_insertion` adoptés,
    `LocalCollector`/`Reads` supprimés).
  - ✅ **Bloc 4 (partiel)** `hir_checks::harness::for_each_user_function` : le driver
    per-fonction que les checks appellent (`double_await`/`flow`/`ownership` adoptés).
  - ✅ **Bloc 3 `NodeBuilder`** (`hir_shared::node_builder`) : le trait d'extension
    `build_expr` que tout porteur d'`ids` implémente (1 accessor `node_ids`). Rollé
    dans **8 passes** (self_tail_call, auto_vectorize, refcount_balance, cse,
    async_lowering/segments+normalize, materialize_temps, drop_insertion) — les
    helpers privés `fresh`/`fresh_id` supprimés, sema mint via le maker partagé.
    **Limite architecturale trouvée** : un site dont le `kind` imbrique des
    `self.…()` ne peut PAS passer par la méthode `self.build_expr(…)` (double
    emprunt `&mut self`) — le libre `HirExpr::new(self.ids.fresh(), …)` marche car
    `fresh()` rend une valeur (emprunt relâché). Ces sites (ex. `async_lowering/
    rewrite`) restent tels quels ou demandent un `let id = …` par site.
  - ✅ **Bloc 4 (complet)** `harness::for_each_user_function` : les **8** checks
    per-fonction l'appellent (double_await, flow, ownership, async_check,
    closeable_check, exception_check, unsupported_features, return_type) + le dernier
    `value_trait_use`.

- **ÉTAPE 8 — passe de consolidation (re-survey 5 agents)** 🟢 (plan idem ;
  survey = hir_builder/analyses/passes/checks + re-review adversariale iso-sémantique
  confirmée byte-à-byte). Nettoyage post-fondation, tout vérifié au **code de sortie**
  du build de tests (leçon `c2685136` : `grep FAIL` masquait un build de tests cassé).
  - ✅ **Correction `strength_reduce`** : mintait ses enfants shl/mul avec
    `HirNodeId::new(0)` (id 0 partagé → viole fresh-id) ; thread un `NodeIdAllocator`,
    `impl NodeBuilder`, mint via `build_expr`. Behavior-neutral.
  - ✅ **Resolver call-target canonique** : nouvelle query L1
    `HirProgram::resolve_call_fid` (`program/call_resolve.rs`). **4 consommateurs**
    délèguent (E0501 `callee_fid`, `exception_check`, `closeable_check` via
    `resolve_method`, `may_throw` — `method_lookup` supprimé). `OwnershipFacts` garde
    son snapshot standalone (survit à un emprunt mutable du programme) ; `element_ownership`
    est name-based (exclu). **Le fold E0501 via OwnershipFacts est REJETÉ** (prédicat
    `container_move` non-partageable) — la query L1 neutre est la bonne forme.
  - ✅ **`string_facts::native_string_fns`** : un seul build partagé par `ffi_string_ownership`
    + `returns_owned_string` (drift channel fermé).
  - ✅ **`probes::block_contains_arena_alloc`** (détecteur arena byte-identique 2→1) ;
    **`push_local`** (dance mint-a-local ; cse + self_tail_call adoptent ; counter-based
    materialize_temps/drop_insertion gardés O(1)) ; **`monotonic_break`** adopte NodeBuilder.
  - ✅ **doc drift corrigé** : `OwnershipFacts`/`hir_shared/mod` ne décrivent plus une
    table `container_move` inexistante.
  - ⏳ **DÉFÉRÉ** (rendement décroissant / risque) : Phase D `LowerCtx impl NodeBuilder`
    (unifie make_expr/make_error sur les 2 moitiés — gros, gain concret faible) ;
    Phase G L0 (`IdTable freeze → FrozenMap` kernel ; `orchestrate` → `pass::Schedule`) ;
    `async_lowering::RefRewriter` NodeBuilder (5 sites, 2 à hoister, async-sensible) ;
    `collect_binding_writes` (near-dup, move cross-couche) ; `stamp_each_function`
    (hétérogène, ~1 ligne/analyse) ; collecteur owned-string-decl near-dup (leak-critical).
    Tous iso-sémantiques quand faits.

- **ÉTAPE 9 — kernels infaillibles + bonne répartition L1 (re-survey 6 agents)** 🟠
  EN COURS (plan `~/.claude/plans/concurrent-plotting-puppy.md`). Nord : le kernel fournit
  des builders **génériques infaillibles** (assert runtime → type-state compile-time) ;
  sema (puis codegen) **appelle juste**. Répartition (décision user) : générique →
  `axle_common`, typé-HIR → `axle_hir`, moteurs → kernel L0, analyse → `axle_sema`.
  Verdict survey : **aucun gros fichier répétitif** (40-65 % = tests) ; le poids est dans
  le **mécanisme cross-cutting** hand-rollé 2× (freeze/id-alloc/schedule/fixpoint).
  - ✅ **Phase 0 correction** (`f6097b74`) : `may_throw` `_=>{}` → `HirExpr::allocation_ctor_type`
    (axle_hir, lock-step `alloc_tier`) — **exception de ctor qui throw n'est plus avalée** ;
    `refcount_balance::refresh_ids` → walk exhaustif (plus d'ids dupliqués) ; set `written`
    mort supprimé (`loop_unroll/random_access`).
  - ✅ **Phase 1a** (`49cdbe85`) : `axle_common::id_alloc::IdAllocator<Id>` générique ;
    `NodeIdAllocator = IdAllocator<HirNodeId>` (alias, API préservée) ; `fresh()` seul bump,
    overflow-checké.
  - ✅ **Phase 1b** (`6b15e926`) : `axle_common::frozen::{OpenMap/FrozenMap, OpenVec/FrozenVec}` —
    write-once type-state (`freeze(self)` consomme → vue sans mutateur → insert post-freeze
    **ne compile pas**). Remplacera les 2 gardes `assert!(!frozen)` (IdTable sema + ModuleCg codegen).
  - ✅ **Phase 2 rapatriement** (`2120cbe8`/`7c188ef5`/`e4d9f9b0`) : `node_builder`, `local_collect`,
    `probes` déplacés `hir_shared` → **axle_hir** (typé-HIR, L1) ; `build_error` ajouté au trait ;
    `hir_shared` ne garde que OwnershipFacts + string_facts. Adopteurs re-pointés sur `axle_hir::*`.
  - ✅ **Re-architecture axle_hir** (`9bf68988`/`8c84bb5f`, demande user) : root **15 → 6** fichiers.
    Bases logiques : `build/` (construction), `query/` (dérivations : local_collect, probes,
    control_flow, array_fill, indices, span_index), `tables/` (builtins, primitive_methods) ;
    facade `pub use` root inchangée (0 churn externe, module re-exports).
  - ✅ **Phase 3 (début)** (`4b4d8243`) : **LowerCtx utilise `NodeIdAllocator` + impl NodeBuilder** —
    le compteur `u32` parallèle éliminé, les 2 moitiés de sema partagent un seul mécanisme d'id +
    le maker `build_expr`/`build_error`. `make_expr`/`make_error` + les 4 sites seed inchangés
    (backés par l'allocator). Iso-sémantique.
  - ✅ **Phase 3 adoptions propres** : `collect_binding_writes` (`794c6b93`, cse adopte, dans `query/`) ;
    `async_lowering::RefRewriter` → NodeBuilder (`684bd0ea`, dernier gap NodeBuilder de hir_passes) ;
    `normalize::fresh_local` O(n²)→O(n) (`da1760e9`, compteur courant).
  - 🟥 **NOT-CLEAN-FIT (gardés corrects tels quels, PAS skippés — raison archi)** :
    - **IdTable → FrozenMap** : `naming.ids` est un **champ stocké** threadé par ref (41 sites insert +
      lecteurs `&IdTable`). Le type-state consume-on-freeze exige un transfert de propriété — impossible
      sur un champ de type fixe sans (a) enum runtime (0 gain compile-time) ou (b) threader 2 types dans
      tout le pipeline (churn massif = la couille). Les lecteurs `&IdTable` ne peuvent déjà pas muter
      (borrow-checker) ; l'assert runtime couvre le cas-bord. **ModuleCg (codegen) = même problème.**
    - **dataflow `<Id>` + point-fixes** : `subclass_closure` a un **contrat d'ordre de déclaration**
      strict (dont dépend l'IR de dispatch d'exception) que le `HashSet` de `propagate` casserait =
      miscompile ; les 2 point-fixes escape sont **leak-critical**. Hand-rollés corrects gardés.
    - **Phase 4 orchestrate → Schedule** : `run_recovering` **n'est pas** une liste de passes uniforme
      (bookkeeping interleavé : take_errors, flags `analyses_run`/`strict_error_model`, 2 gates). Le
      forcer en Schedule ajouterait de la complexité (closures) — moins lisible. Les listes INTERNES
      uniformes (`checks_schedule`/`transforms_schedule`) sont déjà sur Schedule ; l'orchestrateur externe
      est impératif à dessein.
  - ✅ **FLAGSHIP `body_subst`≡`body_remap` → `HirTypeIdRewrite`** (`58b411b5`+`0522636e`) : les 2 walkers
    jumeaux (~200 lignes chacun de match exhaustif type/id-rewrite) collapsés en **un** skeleton partagé
    `axle_hir::build::HirTypeIdRewrite` paramétré par 4 closures (`map_tid`/`map_ty`/`map_fid`/`map_sid`)
    + flag `rewrite_match_arms`. remap = closures hashmap ; subst = fold-prepass `match type` (découplé,
    n'a besoin que du type-map + sink) + closures template→instance + identity fn/string. **~350 lignes
    → une**. Vérifié : integration 11/11 + 6 samples génériques/collections (arraylist/hashmap/hashset/
    generic_arraylist_string) exit 0.
  - ⏳ **RESTE mineur (mécanique, faible valeur)** : `LocalMinter` (drop_insertion/materialize_temps
    détachés) ; `snapshot_then_stamp` (6 analyses, garantie d'emprunt) ; LowerCtx seed/write-back
    (borrow + double-compteur). Phase 5 codegen : `thunk_counter`→IdAllocator seul candidat net (1
    compteur, faible valeur). **Rejeté** : ErrorSink, stamp_each_function, 2ᵉ macro factory.
  - **Leçon plan** : la Phase 3-5 surestimait l'adoptabilité — beaucoup de freeze/schedule hand-rollés
    sont **stored-field / interleavés**, pas value-transition/uniformes → ne collent pas aux primitifs
    type-state/Schedule. Les primitifs (FrozenVec/FrozenMap/IdAllocator/Schedule) restent **corrects et
    valables pour les futurs sites value-transition/uniformes** ; on ne force pas les mauvais fits.

- **Fuite ownership des collections — reste : généralisation owned-class** 🟠 —
  séparée du §2. Le teardown des éléments `string` possédés d'une collection
  (`HashMap<string,…>` / `HashSet<string>` / `ArrayList<string>`, mesuré ~64
  o/itér avant fermeture) est en place : leaf `ArrayElementCleanup::FreeString`
  (release per-slot, no-op sur un littéral via `STRING_STATIC_LEN_TAG`,
  `runtime/src/marshal.rs`), stamp d'instance `HirProgram::owned_string_array_fields`
  (backing `T[]` monomorphisé en `string[]`, jamais un `string[]` utilisateur)
  lu par `synth_dtor`, et nœud `HirStmtKind::ReclaimSlot { place, cleanup }`
  inséré avant chaque store d'écrasement (put-overwrite / réutilisation de
  tombstone `remove`) par `element_ownership::insert_reclaim_and_mark_moves`
  sous le gate public-mutator (jamais un helper rehash/grow). Le même mécanisme
  ferme la fuite `Shared<U>` overwrite-without-move (disposition `RefcountDec`
  sur l'élément déplacé) et stampe le paramètre move-in `ContainerMove::Consumes`
  → use-after-move rejeté `E0501`. Contrat CONV-001 tenu (disposition stampée
  par sema, transcrite par `hir_codegen::mem::reclaim_slot`).

  **Reste ouvert** 🟡 — généralisation à l'élément owned-class (`HeapOwned<U>[]`).
  `ArrayElementCleanup::classify` / `DtorThenFree` sont déjà génériques, mais un
  backing field owned-class n'est ni stampé (pas d'équivalent
  `owned_string_array_fields`) ni consommé : `store_disposition` classe
  `HeapOwned<User(_)>` en consume-only **sans reclaim** (une classe sans dtor n'a
  rien à libérer per-slot ; un `free` non-apparié corromprait). Fermer ça = un
  stamp de backing owned-class + consommation `synth_dtor`
  (`DtorThenFree`/`free`) + retrait du gate d'instance. Ce dernier rend le
  double-free d'alias non-représentable et exige une validation drop-counter sur
  arbre propre — même machinerie déférée (`field_reclaim` / `synth_dtor` /
  codegen `array_free`) que le résidu rehash-before-grow du §2(a) : les deux
  ferment ensemble ou pas du tout.

### 0.05. Sprint-11 bug residuals — fix pass (état)

Second fix pass over the 12 `.claude/audit/sprint-11/bugs/` reports. The
safe, bounded residuals were closed; a few remain deferred with a reason.


**Différé (avec raison, chemin scopé)** :
- **Stdlib metadata F1** : fix complet = `generic_body: Option<HirFunction>` → struct
  export shallow (retire le canal de drift ; le canary n'est que partiel). Massif (miroir
  de tout l'arbre HIR).
- **GENERICS B2-B5** (noisy-fail `body_remap`) : chemin user-facing, dépend de la complétude
  de la map d'ids (invariant subtil, non-local) ; durcissement erroné casserait des collections
  user hors corpus. Après analyse dédiée, pas en balayage. B6 : non-bug (clé `Debug` injective).


**Confirmés blocked / disproportionnés (investigués finement, non fixés)** :
- **VECTOR shuffle-via-variable** + **PATTERN N2 (const-bool)** : les deux exigent de
  const-évaluer une valeur (init de variable / valeur du const) **au site du check dans
  `hir_builder`**, or `const_fold` tourne *après* (hir_passes) → infra absente à ce point.
  Edge cases (over-reject rare / latent codegen). `ConstEq` porte une *référence* au const,
  pas sa valeur.
- **GENERICS B6 (clé cache = `Debug`)** : non-bug (le `Debug` dérivé est injectif
  aujourd'hui). Fix « clé structurelle » = cascade `Eq`+`Hash` sur `HirType` et tout ce
  qu'il contient (`FunctionSig`/`ArraySize`/…), OU clé-hash à **risque de collision** (pire).
  Disproportionné pour un smell. B1-B5 (noisy-fail) : latent-inatteignable + load-bearing.
- **VISITOR choke-points** : même le walker le plus simple (`break_continue`) a une
  sémantique **par-variant nuancée** (un `ForLoop` visite init/cond/update à profondeur
  *externe*, le corps à profondeur *interne*) — un classifieur `is_loop()` uniforme
  **changerait le comportement**. Refactor par-walker à haut risque (sûreté mémoire),
  pas un swap mécanique. Latent (aucun trou déclenchable).
- **CROSS F1** : « struct export shallow » pour `generic_body` = mirroir figé de **tout
  l'arbre HIR** (body = `HirBlock`/`HirStmt`/`HirExpr`), énorme. Le canary `size_of` reste
  la garde pragmatique. F8 : intentionnel (miroir du lowering sema).
- **RUNTIME S3-1** : voir ci-dessus (fix 4 couches + bump schéma pour une fuite bornée).

### 0.06. Sprint-11 perf review — latent soundness hazards (deferred)

Sound today but load-bearing on an external invariant, not on the analysis
itself — none reachable at the current language surface, each deferred with a
fix sketch (🟡).

- ✅ **`returns_fresh` ignores owned-local reassignment — CORRIGÉ.**
  `escape/origin.rs` `OriginMap` gains a separate `reassigned` set, populated
  by a `visit_expr` that records the `LocalId` target of any
  `Assign`/`Compound`/`IncDec`, queried through `local_is_reassigned`.
  `drop_insertion::returns_fresh::is_fresh_owned` now disqualifies a returned
  local that is reassigned anywhere in the body (`origins.lookup_local(..).is_some()
  && !origins.local_is_reassigned(..)`), so a `let m = new T(); m = alias; return m;`
  is classified NOT-fresh — the caller's `let x = f()` binding is left un-freed
  (a memory-safe leak) instead of double-freed. The invalidation is kept in a
  *separate* set on purpose: `resolve`/`lookup_local` still return the origin at
  every use for the escape passes, which need the origin of a moved-then-reassigned
  local (`consume(p); p = new U();`) to escape the *first* alloc — removing it
  there would drop that alloc onto the stack and dangle the callee (a UAF the
  literal "invalidate the origin" reading would have introduced). Guards:
  `returns_fresh.rs` unit tests `test_returns_fresh_return_reassigned_local_is_not_fresh`
  (fails without the guard: the stale origin stamps it fresh) + its positive control
  `test_returns_fresh_return_unreassigned_local_is_fresh`.
- ✅ **`param_ref_attrs` write-through-a-computed-pointer — CORRIGÉ** (landed;
  vérifié dans le code). `RefWalk::write_base` route un base qui ne s'enracine pas
  sur un unique paramètre (`write_base_root == None` : arithmétique de pointeur,
  receveur indirect) vers `mark_computed_write_base`, qui marque **tout** paramètre
  nourrissant la base à la fois `written` (tue `readonly`) et `read` (tue
  `writeonly`). Miroir écriture du backstop de capture. Latent (le type system
  rejette `ptr+off`) mais sound si l'arithmétique brute atterrit. Gardes : tests
  `test_walk_computed_write_base_marks_written_and_read` +
  `test_walk_computed_write_base_of_self_marks_receiver`.
- ✅ **`termination` destructor edges are not call edges — CORRIGÉ** (landed;
  vérifié). `termination/call_edges.rs::build_ctor_dtor_lookups` construit un index
  classe→dtor ; `TerminationWalker::record_dtor_edge` route les arêtes des teardowns
  insérés par le compilateur (`StackDtor` / `DropOwnedObject` / `FreeArray` +
  `ReclaimSlot` `DtorThenFree` / `DropEnumPayload` owning-object) via le même
  `record_edge`, donc un destructeur qui ne retourne jamais nie la preuve de sa
  fonction englobante. LIMITE documentée dans le `//!` de `record_stmt_call_edges` :
  la chaîne d'`if let` n'est PAS compile-exhaustive — un NOUVEAU `HirStmtKind`
  émettant un `__dtor` échapperait au gate ; `loop_class` reste le tripwire
  d'exhaustivité pour le reste.
- ✅ **`termination` treats `new Foo()` as an opaque call — CORRIGÉ** (landed;
  vérifié). `visit_expr` résout `expr.allocation_ctor_type()` contre `ctor_lookup`
  (partagé avec `call_graph::build_ctor_lookup`) et nourrit l'arête ctor au
  fixpoint ; `super(...)` via `sc.base_ctor`. Une fonction qui alloue garde donc
  sa preuve `willreturn`/`mustprogress` au lieu de la céder à un appel opaque
  fantôme. Un miss (pas de ctor enregistré) reste opaque (direction conservative).
- **`termination` assumes a body-less leaf returns.** The callee gate seeds
  its fixpoint with every `native` declaration and treats `Builtin` /
  `VectorBuiltin` intrinsics as returning. Load-bearing on an external
  invariant: no shipped `axle_runtime` / `axle_stdlib` native spins forever
  without carrying `noreturn`. Denying them instead is sound but forfeits
  `willreturn` on anything that transitively reaches `Console::println` —
  i.e. every real program — so the assumption is deliberate. Revisit if a
  blocking/diverging native ever lands without `noreturn`.
- **Sound mono-thread mutex elision** (`concurrency/mutex.rs`). A first cut
  keyed `axle_mutex_lock`/`_unlock` elision on a global `threads_spawned()`
  snapshot; it was reverted as an S1 — the snapshot is falsifiable by a
  `spawn` *inside* the held `synchronized` block, which flips the flag
  mid-critical-section, so a peer thread joining on the same key finds no
  registered entry and "acquires" a fresh uncontended mutex (lost updates,
  broken mutual exclusion). The lock now always registers a real per-key
  entry. A sound elision must key on genuine *per-lock* contention (was this
  specific key ever contended?), not a process-wide has-any-thread-spawned
  snapshot — deferred until that contention signal exists. The registry
  sharding that landed alongside it (`[Mutex<HashMap>; MUTEX_SHARD_COUNT]`)
  is sound and kept.
- **Reactor unit-test isolation** (`concurrency/coro/mod.rs`). The IO-reactor
  unit tests (`test_io_pollable_completes_through_the_loop`, …) share the
  process-global task table and run in parallel under `cargo test`, so a
  concurrent test's `advance_io_round` can poll another's registered pollable —
  a low-probability flake surfaced once under full-workspace load (product path
  sound: the reactor sample runs stably, no starvation). Fix: serialize the
  reactor unit tests (a shared test mutex / `#[serial]`) or reset the global
  table per test. Test-only; not a runtime hazard.

### 0.1. Sprint-08 drop/refcount — end-to-end sample proof (deferred)

The sprint-08 `hir_passes` audits (refcount_balance / drop_insertion /
loop_misc / inline_trivial) are landed and unit-tested (git log). The only
open tail is an end-to-end `compile_pass` proof of the `FreeArray`
declaration-alias single-free (`let b = make(); let a = b;`) and the weak
alias single weak-dec (`let w2 = w1;`). Blocked on surface syntax: a
function returning a **dynamic** `T[]` is not cleanly expressible today
(`malloc<T>(n)` yields a raw `T*`, a literal `[…]` yields an inline `T[N]`),
so the heap-array-return path has no surface form to sample. Re-open when a
`T[]`-returning surface lands.

### 0. ACTIVE WORKLIST — UAF / leak teardown blockers

What survives of the L-2…L-5 teardown chantier (B1/B2/B3 = L-4/L-5
landed; closed items live in `git log`). Every step's merge gate is
the anti-double-free tripwires (`cargo test -p axle_cli --test
integration` compiles+runs the whole corpus; a double-free shows as
exit `None`/SIGSEGV).

**B4 — Handle-class drop (L-2, e.g. HashMap) — RISKIEST, do last.** A
handle is an `i64` (`HirType::User(id)`, `id ∈ stdlib_handle_classes`);
`let m2 = m` copies the i64 → aliasing, naive per-local delete
double-frees. AND no `__dtor`/`_delete` is synthesised for handle
classes today. Needs a single-owner analysis for `i64` handle locals
(move semantics or an origin map) + a registered teardown shim. The
B2 alias machinery (DropArray skip set) is the model.

**B4-fix — handle moved into an async callee was double-closed (LANDED).**
The B4 scope-exit `CloseStdlibHandle` (landed in `df6385314`) is gated by
`moved_out` / `explicit_freed`, but `collect_moved_out` decided a move off
the sync-only `OwnershipFacts::retains_arg`. That reading cannot see that
`handle(peer)` — an **async** callee — captures `peer` by value into its
heap coroutine frame (the frame teardown frees only `string` fields, never
a captured handle). So an owning async fn that accepts a handle in one fn
(`let peer = await srv.acceptAsync()`) and dispatches it to a *second*
async fn that closes it emitted a fall-through close on `peer` — a second
`handles::release` racing the handler's `peer.close()` = double-free /
SIGSEGV. It first bit the `tests/http_server` benchmark (batch()/handle()
split): the server double-freed on the first request and stopped accepting.
The same-function `async_echo_event_loop.axle` could not surface it (its
`peer.close()` sits in the accepting fn, so `collect_explicit_handle_closes`
already covered it). **Fix**: `collect_moved_out`'s `Call` arm reads the
async-aware `retains_arg_async` (the exact reading the escape pass already
takes — the two must not diverge), with the same strong-refcounted
co-ownership exception as the `EnumCtor` payload case. **Guard**:
`tests/samples/compile_pass/concurrency/async_socket_moved_into_handler.axle`
(reds without the fix — double-free → exit `None`/SIGSEGV). ⚠️ authored but
NOT yet run in this session; validate it fails-without / passes-with via
`cargo test -p axle_cli --test integration` before closing. Doc:
[`sema/transforms/async-lowering.md`](../docs/sema/transforms/async-lowering.md)
§"Why this position".

**B-S2 open increments** (leak-only, never double-free; the core +
ctor-throw cases are landed — see
[`memory/runtime/destructors.md`](../docs/memory/runtime/destructors.md)
§"Owned-local cleanup on a propagated exception"):
- (ii) propagation to an enclosing `try` in the *same* frame (codegen's
  case-A path drains only synchronized cleanups);
- (iii) a throwing call buried in a block-expression (stamped with the
  outer scope, missing the inner-block locals).

---

### 2. Open runtime bugs

- ✅ **`fast_float_reduction`'s control half is no longer vacuous at `-O3`.**
  The pair brackets auto-vectorisation: the `@fast` sample must vectorise with
  fast-math, the control must stay scalar. The control previously seeded its
  array with `arr[i] = i + base` (`base = argc() - 1`), whose sum has the
  closed form `136 + 17·base`; LLVM 21 folded the whole float reduction away at
  `-O3`, so the "stays scalar" assertions held on an empty body. Redesigned to a
  **non-affine recurrence** `arr[i] = i + base * arr[i-1]` over the opaque
  `base`: at runtime (`base == 0`) it is exactly `i as f64` so the sum is still
  136.0, but symbolically each element is a degree-`i` polynomial in `base` that
  SCEV cannot close-form, so a real scalar `fadd`/`fmul` chain survives -O3.
  The guard that keeps it fixed: `fast_float_reduction_control_stays_scalar`
  (`crates/6-tools/axle_cli/tests/integration/fast_float_reduction.rs`) now
  asserts `has_scalar_fadd(&ir)` — the non-vacuity witness that was impossible
  against the old folding seed — alongside the two scalar-only negatives, so a
  revert to any foldable seed re-reddens the guard. Sample:
  `tests/samples/compile_pass/simd/fast_float_reduction_control.axle`
  (language contract, CONV-034).

- 🟡 **`tests/http_server/README.md` §"What the numbers show" is stale — it
  describes a gap that measurement no longer finds.** It claims Axle is
  "~2–3× slower at `ITERS=200k`" (the regime where the fixed per-request async
  cost dominates) and "within ~1.3×" at `ITERS=1.5M`, then builds a perf
  agenda on that gap: coroutine frame allocation, event-loop round-trips, and
  a fresh reply-body `AxleString` per request, concluding "beating C here
  means a reusable / stack reply buffer". A run on this box (Windows,
  `windows.sh`, `-O3`, all three servers byte-identical, 0 errors) puts Axle
  at parity in **both** regimes: `ITERS=1.5M` → 819.6 rps vs C 814.9 / Rust
  825.1; `ITERS=200k COUNT=10000` → 4196.0 rps vs C 4269.0 / Rust 4254.8
  (1.7% off C, not 2–3×). Presumably the eager-fast-path / `repeat`-in-place /
  `writeAsync`-from-string-bytes work already landed the win the section is
  still asking for. **Partial:** the README body no longer prints invented
  figures (it points to running `linux.sh`/`windows.sh` + this §2), and a
  banner now heads the section flagging that the "remaining gap" agenda (stack
  reply buffer, pooled coroutine frame) is a hypothesis contradicted by the
  single Windows parity run and pending a Linux re-measure — no Linux figures
  were invented (this session cannot run benches). Still needs a Linux
  re-measure before the agenda paragraphs are rewritten or dropped.

Surface bugs surfaced by the stdlib compile_pass coverage sweep
that still need investigation or are dependent on bigger fixes:

Bugs surfaced by the public-book snippet-compilation sweep (each
reproduced with a minimal program through `axle build` + run):

- ✅ **Loop-local object smuggled to an outer local via `x = cur` reads a
  re-zeroed stack slot on the next iteration — CORRIGÉ** (vérifié dans le
  code). When an in-loop `new Wrap()` is stack-promoted (a single reused
  entry-block alloca) and reassigned into an outer-scope local (`prev = cur`),
  that outer local aliases the reused slot; the body's per-iteration
  `store zeroinitializer` wipes it to 0 before the next iteration reads
  `prev.value`, so a cross-iteration read observed 0 (a wrong value, not a
  crash). Root cause was escape/tier: an object escaping its iteration through
  a reassigned outer local must not be stack-promoted into a per-iteration
  slot. Fix landed in `escape/collector`: `EscapeCollector::outlives_iteration`
  marks the allocation escaped when a reassignment `target = rhs` writes into a
  slot that outlives the loop (`HirLValue::Param`, or a `Local` whose
  `decl_loop_depth < loop_depth`), so `record_local_reassign` → `mark_if_heap`
  keeps the `new` heap/arena-resident and every iteration gets a distinct
  address. `loop_depth` / `decl_loop_depth` are tracked in `collector/walk.rs`
  (a `ForLoop` init pinned at the enclosing depth first). Regression guard:
  `compile_pass/memory/loop_outer_local_alias_cross_iteration.axle`
  (`EXPECTED_EXIT: 10`; returns 14 without the fix). Unrelated to the
  `loop_arena_scope` origin-based fix (correct — no arena mark/reset is emitted
  for this loop); `arena_loop_outer_alias_no_uaf.axle` stays a separate clean
  arena-scoping guard.
- ✅ **Nested class-field of a heap object read across the `spawn`
  boundary SIGSEGVs.** Closed by `a19250c4` (`fix(sema): escape a
  container when a pointer-bearing field read of it escapes`). The fault
  was never marshalling: `SpawnArgsLayout` ferries a class-typed field as
  a plain pointer like any other arg. It was escape analysis failing to
  peel a `job.dayState` field read to its receiver, so the *container*
  was stack/arena promoted and its destructor freed the nested object at
  scope exit while the worker still pointed at it — a use-after-free, not
  a lost capture. The fix is sema-only (`escape::peel_escape_receiver`,
  read by `escape::collector::mark_if_heap` and the arena `FrameWalker`);
  codegen `concurrency/{thunk,spawn}.rs` — the suspected site — was
  correct throughout, per CONV-001.
  Guards: `concurrency/spawn_nested_class_field.axle` (one-level peel) and
  `concurrency/spawn_nested_class_field_grandchild.axle` (the peel's
  transitive half: `spawn worker(o.job)` reading `j.dayState.x` escapes
  `o` and must propagate down the owned chain to the grandchild). Both
  return a garbage exit code if `peel_escape_receiver` regresses to
  `None`.
- **Stale embedded stdlib metadata degrades `throws` contracts
  silently.** ✅ **CORRIGÉ** — la fenêtre de péremption est fermée par
  un stamp de contenu vérifié au démarrage du CLI.
  `build_modules/fingerprint.rs` (compilé à la fois dans `build.rs` et
  dans `src/lib.rs`, donc producteur et consommateur partagent l'algo
  par construction) hache l'arbre source (`fingerprint::SOURCE_ROOTS` =
  `axle/`, `native/`, `build.rs`, `build_modules/`) ; `build.rs` stampe
  le digest dans le rlib (`STDLIB_SOURCE_FINGERPRINT`), et
  `axle_cli::stdlib_guard::ensure_fresh_stdlib` le recompare à l'arbre
  au démarrage des commandes qui lisent les contrats stdlib
  (`build`/`run`/`check`/`bench`/`profile`). Mismatch → erreur typée
  `StaleStdlib` + exit 1 nommant `cargo build -p axle_cli`. Le digest
  est **content-addressed** (un `touch` / `git checkout` ne rougit pas)
  et toute lecture impossible de l'arbre dégrade en
  `SourceDrift::Unavailable` — un compilateur installé n'est jamais
  bloqué. Aucun bump de `CURRENT_SCHEMA_VERSION` : le stamp voyage à
  côté du blob (`cargo:rustc-env`), pas dedans, donc le canary
  `stdlib_metadata_shape_is_pinned_to_schema_version` et le tripwire
  `#[serde(default)]` restent intacts. `SOURCE_ROOTS` sert aussi de
  liste `cargo:rerun-if-changed=` (mêmes 4 racines qu'avant — coût de
  rebuild inchangé), donc le déclencheur cargo et la surveillance du
  garde ne peuvent plus diverger.
  Reste ouvert (mineur) : `axle-lsp` embarque le même blob et n'appelle
  pas encore `source_drift()`. ✅ **`axle-mcp` unifié** : `doctor` /
  `axle_stdlib_freshness` (`tools/health.rs`) lisent désormais
  `axle_stdlib::source_drift()` (content-addressed) au lieu du walk mtime
  maison — qui comparait de surcroît contre un chemin faux
  (`crates/axle_stdlib` au lieu de `crates/5-stdlib/axle_stdlib`, donc
  toujours `unknown`) et donnait des faux positifs sur un `touch`. Reste :
  router `axle-lsp` sur le même `source_drift()`.
- ✅ **Enum owning payloads — `Shared`/`Weak`/dynamic-array variants —
  CORRIGÉ.** Scalars, `string`, et owning objects (`HeapOwned<User>`)
  étaient déjà couverts ; les trois shapes restantes le sont désormais, le
  gate E0001 levé une fois le drop path réel en place :
  - **SSOT** `HirType::enum_payload_owns_resource` (`ty/classify.rs`) répond
    maintenant `true` pour `HeapShared` / `HeapWeak` et un `Array` **dynamique**
    (un `T[N]` statique est inline, reste `false`). Comme le gate
    `is_supported_payload` (`hir_builder/type_def/enum_.rs`), le collecteur
    `collect_owning_enums` (drop_insertion) et le `field_drop` de codegen
    lisent tous ce prédicat, l'étendre lève le gate et arme le drop path aux
    trois sites en lock-step (l'`debug_assert` de `field_drop` garde le
    lock-step honnête).
  - **codegen** `hir_codegen/stmt/drop_enum.rs` : `DropEnumPayload` émet pour
    chaque variante active un `emit_refcount_dec_with_drop` (`Shared`, dtor +
    `axle_shared_free` sur le dernier drop, atomicity via `refcount_atomicity`,
    site node-less), un `emit_weak_dec_slot` (`Weak`), ou le walk par-élément +
    free tier-correct (`T[]`) via le nouveau `lower_free_array_ptr` —
    `lower_free_array` refactoré pour accepter un **pointeur brut** (le pointeur
    d'union du payload) au lieu d'un `&HirExpr` (dispatcher inchangé).
  - **sema** `hir_passes/refcount_balance` : `collect_enum_ctor_incs` pose un
    `RefcountInc` co-ownership au site `EnumCtor` pour chaque payload
    strong-refcounted **aliasé** (fresh alloc → pas d'inc). `MovedOutCollector`
    (drop_insertion) exclut les payloads strong-refcounted du move set, donc la
    source garde son propre dec — la paire inc/dec balance exactement comme un
    store de champ. Ordre : inc **avant** la construction (préfixé au
    statement), source dec + enum dec à la sortie de scope → jamais de
    double-free.
  - **Gardes** (drop-counter, échouent sans le fix — cell=0 fuite / abort
    double-free) : `compile_pass/memory/enum_payload_shared_drop_balanced.axle`
    (côté DEC : fresh moved-in ; côté INC : alias co-owned) et
    `compile_pass/memory/enum_payload_dynamic_array_drop_balanced.axle`
    (`Shared<Guard>[]` payload, walk par-élément observable). Les deux anciens
    `compile_fail/enum_payload_*_rejected.axle` sont supprimés (le rejet E0001
    n'existe plus).
  - **Limite documentée** : un `EnumCtor` d'un payload `Shared` **aliasé**
    construit dans une position value-block imbriquée (`let c = { ...; V(s) }`)
    non atteinte par `rewrite_value_blocks` peut manquer son inc → risque de
    double-free ; les positions réalistes (init directe, retour, assign,
    branches `?:`/`match`) sont toutes couvertes. Un payload `Shared` **frais**
    (le cas courant) n'a jamais besoin d'inc, donc n'est jamais concerné.
- **Owning collections (`Shared<U>` elements) — one leak, one fragile signal.**
  `ArrayList`/`HashMap`/`HashSet<Shared<U>>` add/get/iterate/grow/rehash/set/
  removeAt are sound (`instantiate::element_ownership` inc + destructor dec,
  drop-counter samples).

  (a) **Overwrite-without-move is CLOSED**, not open: `insert_reclaim_and_mark_moves`
  emits a `ReclaimSlot`(`RefcountDec`) on the displaced element before the store,
  pinned by `compile_pass/memory/hashmap_shared_put_overwrite_balanced.axle`.
  The inc/dec **order** is the safe one and is load-bearing: `method_clone`
  runs `insert_element_incs` *first*, then `insert_reclaim_and_mark_moves`
  walks the already-rewritten body, so the emitted order is
  **inc(new) → dec(old) → store**. Under `m.put(k, v)` twice with the *same*
  `v`, that reads +1 then −1 on one object (net 0, survives); the reverse order
  would dec a sole reference to zero, free it, and let the inc resurrect a
  dangling pointer.

  The **surviving leak has a different root cause** than "overwrite without a
  dec". `clear` (meta reset) and `remove` (tombstone) leave the element
  *unreachable but still live* in the backing buffer; it is released only by the
  destructor's full-capacity sweep. When a `__rehashInto` / `__growTo`
  intervenes first, it copies only the **live** entries and frees the old buffer
  **bare** (moved-from classification) — those elements are dropped on the
  floor. Measured with drop-counter repros on a clean tree
  (`HashMap<i32, Shared<Guard>>`, one shared drop cell):
  clear-only → 10/10 (no leak, the sweep catches them);
  clear + forced grow → **48/50** (2 leaked); remove ×10 + forced grow →
  **43/50** (7 leaked).

  **Not fixable from `.axle`** — measured, not assumed. Binding each dead slot
  to a local in `__rehashInto` (`let deadVal : V = oldVals[i];`, intending the
  local's scope-exit dec to release it) changed nothing (48/43 unchanged): a
  carried body bypasses `refcount_balance`, and `element_ownership` only stamps
  **param stores**, so an `Index`-read local gets no dec. Closing it needs the
  deferred sema work — a per-element dec on the abandoned buffer plus a null-out
  of the moved-out slots (so the sweep's null-skip makes the two halves
  disjoint) — i.e. the same "retrait du gate d'instance" machinery
  (`field_reclaim` / `synth_dtor` / codegen `array_free`) already parked above.

  (b) **`internal_helper_fids` reachability signal — unreachable today, PROVEN,
  but the reachability half is already wrong.** The signal marks any method
  called from a sibling. Enumerated at HEAD: HashMap/HashSet → {`__rehashInto`,
  `__insertRaw`}; ArrayList → {`__growTo`, `indexOf`, `sort()`,
  `sortDescending`, `__introsortDescending`, `__floorLog2`, `__introsort`,
  `__reverseRange`, `__swap`, `__heapSort`, `__partition`, `__insertionSort`,
  `__siftDown`, `__radixSort`}. That set already contains **three public API
  methods** — `sort()` and `sortDescending()` (reached from the `sort(dir : Sort)`
  overload) and `indexOf` (reached from `contains`).

  The signal is thus *necessary but imprecise*. Necessary: without it
  `__insertRaw` would be inc'd and over-count on every rehash (a leak).
  Imprecise: those three public methods are misclassified, and it costs nothing
  only because the **per-store filter** absorbs it — none of them param-stores an
  element, so there is no inc to strip. Proof that no method satisfies both "in
  the internal set" and "param-stores a *fresh* element": `__insertRaw` is the only member
  that both takes an element param and param-stores it, and its sole caller
  `__rehashInto` passes `oldKeys[i]` / `oldVals[i]` — `Index` reads, i.e. moves.
  Every other member either takes no element param (the sort family, `__growTo`;
  `__swap` takes indices, and its stores read an `Index`/local, not a `Param`)
  or only reads it (`indexOf`). `__insertionSort`'s `self.data[j+1] = key`
  stores a *local*, not a `Param`, so it is correctly not inc'd. `ArrayList.set`
  reaches its slot through `setUnchecked`, which lowers to the **same**
  `Assign` → `HirLValue::Index` node (only `check` differs), so it does keep its
  inc.

  The margin is one natural method wide: an `addAll` / `putAll` / copy-ctor
  calling `self.put(…)` puts `put` in the internal set, stripping its inc **and**
  its reclaim on *every* call — including direct user calls — - i.e. a
  double-free. The origin-based fix is interprocedural (a param is moved-in iff
  every intra-class call site passes a backing-store `Index` read) and needs one
  fact more than origin: whether the source buffer is being *abandoned*, since
  `addAll` reading a live foreign container must **not** dec its source. That
  lands in `field_reclaim` / `drop_insertion` — the same deferred machinery as
  (a)'s residue, so the two close together or not at all.
- **`std/io` async streams segfault at runtime.** `FileInputStream.readAsync`
  / `FileOutputStream.writeAsync` (instance `native fn` returning `Future<…>`
  via the `Offload` worker, mirroring `Socket.readAsync`) compile + link but
  SIGSEGV when run. The net async path works, so the suspect is marshalling an
  `i8[]` buffer argument to an instance `native fn` on a handle class (net
  passes scalars/strings, not arrays). The architecture is settled — async on
  the concrete file streams, never on `File` — and the native shims live in
  `git log` (removed from `native/io/` until the runtime path is fixed). The
  `.axle` methods are withheld so no segfaulting API ships.
- **Trait-typed fields — class-implementer case gated with E0709; boxed-value
  field works; full owning lowering specced.** A field like
  `source : own InputStream` parses (commit 98b9f37c) but the ownership
  qualifier is dropped in lowering (`type_def::lower_field` reads neither
  `own` nor `shared` — the parser collapses both onto a `StructField.is_shared`
  bool sema never consults). The field *storage* lowers to a **guarded** opaque
  pointer (`decl_types` / `types.rs` route `User(trait)` through
  `trait_type_ids`), so the historical "SIGSEGVs codegen" claim appears **stale
  post-guard-seeding**: a **boxed value** field (primitive / `struct` / `enum`
  coerced into the trait, §5.11.5) demonstrably compiles + runs, memory-safe,
  conservatively leaked — `compile_pass/oop/primitive_to_trait_value_escaping.axle`
  stores a boxed `i32` into `Holder.item : D`. The genuine open defect is the
  **class-implementer** field: a class object stored in a trait field leaks
  (its `own`/`shared` qualifier dropped → never freed / never refcounted).
  ⚠️ Whether the class path also *still segfaults* (vs. leaks only) is
  **unverified this pass** (no build); a class→trait-field repro
  (`class C : Trait; class W { f : Trait; ctor(own c : Trait){ self.f = c; }
  fn m(self){ return self.f.method(); } }`, drop-counter / exit-code) should
  settle it — @debugger / @tests.
  **Landed (this pass — needs `cargo build -p axle_sema` + corpus verification,
  I could not build):** `hir_checks::trait_field_gate` rejects a trait field
  whose trait has a genuine **non-box class implementer** with **E0709**,
  telling a real implementer from a §5.11.5 box via `trait_box_rows.box_class`
  (a `(trait, class)` `trait_vtables` key whose class is not a box). Run in
  `run_value_trait_check` alongside E0605, gated off LSP/stdlib. Partition:
  zero-implementor field → E0605, class-implementer field → E0709,
  boxed-only-value field → **allowed** (so the escaping sample stays green —
  the load-bearing regression guard for the box-exclusion predicate). Sample
  `compile_fail/oop/trait_typed_field.axle` (E0709). New code: `error/code.rs`
  E0709, `error/msg/unsupported.rs` factory, `hir_checks/trait_field_gate.rs`,
  wired in `hir_checks/mod.rs` + `pipeline/orchestrate.rs`. *A trait field that
  silently drops a class's ownership can no longer ship past sema.*
  **Specced (the rest — @architect / @dev, needs build verification):** the
  bounded owned/borrow-field slice that unblocks `BufferedInputStream` —
  (1) AST/parser: carry a 3-way ownership on the field (`own` vs plain-borrow
  vs `shared`); today the parser loses the `own`-vs-borrow distinction (both →
  `is_shared=false`); (2) sema `lower_field`: wrap the field type by tier
  (`own`→`HeapOwned(User(trait))`, `shared`→`HeapShared(...)`,
  plain→`Borrow(...)`), so the existing pointer-field / refcount / drop
  machinery transcribes it; (3) hook `calls::trait_box::try_box_coercion` at
  the field-store site (`expr/assignment/mod.rs::assign`, between the rhs
  lowering and `check_assignable`, mirroring `var_decl.rs`); (4) `own`-field
  single-free needs the deferred **owned-trait representation** (freeing a
  `HeapOwned(User(trait))` field requires an RTTI-dispatched destructor — the
  same gap §5.11.5 defers), so the borrow-view slice (leak-accepted, memory-
  safe) lands first and the owning slice follows the owned-trait rep.
  Meanwhile `std/io` keeps its file-only text wrappers (`BufferedReader` /
  `BufferedWriter` / `PrintWriter` over a `FileInputStream` /
  `FileOutputStream`, handle-steal) as the stopgap.
- **Enum modernization — remaining blockers.** The `enum as <int>` cast +
  facade pattern (shipped for `LogLevel`) modernizes a native-fn module
  cleanly, but two cases are still blocked:
  - **Enum-typed builder method on a native handle class** (e.g.
    `HttpRequest.setMethod(HttpMethod)`). The *synthesis-side* discriminator is
    fixed: `stdlib_class::synthesize` keys "regular heap vs native i64 handle"
    on the class's **native instance surface**
    (`declares_native_instance_method` — any `native fn m(self, …)`), which is
    the handle receiver ABI itself and is stable under adding a façade. The
    same change corrects three standing misclassifications: `Process` (native
    handle, read as regular because of its two `static fn` delegates — the bug
    already live), `Pair` and `DefaultRankable` (read as handles, binding a
    `_new` symbol no Rust shim defines).
    What still blocks `HttpMethod` is one layer down: the façade body is
    compiled into `stdlib.bc` by the stdlib's own build, where the class is a
    locally-declared class and `self` is a struct pointer — while the user side
    now calls it with the `i64` handle. Unblocking needs the declaration-side
    lowering (`hir_builder::type_def::class`) to stamp the same verdict so the
    façade body compiles with the handle receiver. That reaches every class
    carrying a `native fn`, user classes included — an @architect call, not a
    local fix. `HttpMethod` stays parked on it.
  - **DayOfWeek** (datetime) deferred — low value vs the 7-branch int→enum
    facade + native-shim rename boilerplate.
  - *Cross-module enum + class reference at self-build is no longer a
    blocker:* prediscovery now captures enum declarations (with const-folded
    discriminants) and class-method signatures, and `scoped_path` /
    `lower_type_ref` synthesise an enum from metadata on demand, so a sibling
    module names an enum type, writes `Enum::Variant` (bare or imported), and
    calls a sibling class's methods at the same build pass. A still
    *module-qualified* variant path (`fs::SeekOrigin::END`, where the namespace
    is `fs::SeekOrigin` not a bare/imported `SeekOrigin`) stays unresolved —
    `scoped_path` treats it as a complex namespace; `use …::SeekOrigin;` then
    bare `SeekOrigin::END` works.
- **No virtual dispatch (documented behaviour, design pending).** A
  base-typed receiver always calls the base method — including
  `self.method()` inside a base-class method. User `trait`s are
  declaration-only: `implements` conformance is not checked and
  trait-typed values are rejected. The book presents inheritance
  as field/API reuse and avoids claiming polymorphism; revisit both
  together when RTTI-based dispatch lands.

- **`ThreadPoolExecutor` — sema wiring landed, dispatch still
  missing.** `stdlib_meta.bin` carries `trait` declarations
  (`1829d0a0`) and sema synthesises them on demand via
  `stdlib_class::synthesize_trait` (`6180bd74`,
  `lower_type_ref` falls back to `find_trait_any_module`
  when `User(name)` isn't a class). The conservative skip in
  `synthesize_module_namespace` was relaxed to allow trait
  refs through. Remaining work: validate
  `class X implements Y` conformance against the synthesised
  trait methods, and wire the actual `Runnable` callback
  ABI for `execute(task: Runnable)` — both gated on lambdas
  (§3.5).

- **`axle_mutex_destroy` codegen cabling missing.** Runtime FFI
  + `HirStmtKind::MutexDestroy` variant + codegen lowering all
  exist ; the cleanup-pass producer side (recognising a binding
  whose lifetime owns a mutex slot) is the open hook. No user
  surface today produces such bindings — `synchronized (lock)`
  operates on stable globals or struct fields, so the runtime
  registry doesn't grow under current programs. Will require
  wiring once a stdlib `Mutex<T>` user API lands.

- **Exception payload heap cleanup for subclass layouts > base
  size (sprint-01 MEMORY G-01).** Today every native throw shares
  one thread-local 24-byte placeholder ; once user-subclass
  exceptions carry their own fields (gated on field-inheritance,
  §11.4), each throw allocates a layout-matched instance via
  `libc::malloc` that must be freed at `axle_take_exception` /
  unhandled-handoff time. Track lifetime through the same
  ownership infra above.

- **DSE store-forwarding bookkeeping under watch.** The compound-assign
  init-store miscompile (`let mut x : f64 = 9.0; x /= three();`) no
  longer reproduces, but the implicated bookkeeping
  (`assignment::{compound, track_pending_store_for_dse,
  record_gep_store_forwarding}`) is still live; the exact repro is
  pinned as `tests/samples/compile_pass/optimize/compound_call_keeps_init_store.axle`.
  Nothing to do unless the tripwire reddens.

- **`axle_lsp` hover on inlined identifiers** — mitigation in
  place : LSP disables `inline_trivial` via
  `AnalyzeOptions::with_inline_trivial(false)`. Tripwire if the
  toggle is removed.
- **`axle_stdlib::handles::with_or_default` race window** —
  closure read while another thread frees the handle. Investigate
  during §16.1 concurrency-fixture sprint.
- **`#[axle_native]` proc-macro panic-cross-FFI = UB** — if a
  native fn panics, unwinding crosses the C ABI. Covered as a
  by-product of the syscall layer chantier (§3.4) which routes
  every native fn through a `Result`-returning shim.
- **Cross-platform codegen (Windows MSVC vs Linux ELF vs macOS
  Mach-O)** — tests thin ; gated on CI matrix expansion.
- **A thrown exception object is never freed** — `throw Boom(7)` lowers to a
  bare `malloc` (`%T.Boom`) handed to `__axle_throw`, and no path frees it:
  not the `catch` that binds it, not the unwind chain, not
  `axle_future_cancel` (which removes a `Done` entry, frees a
  `result_owns_string` payload, and drops the `exception` field's
  `StashedException` — whose `ptr` is an independently-owned heap object with
  no `Drop`). Verified on the plain synchronous path: a `try { throw }
  catch { }` program's `-O0` IR contains one `@malloc` and zero `@free`. So
  every `throw` leaks its object, caught or not — the exception model has no
  owner for the thrown value. Consequence to keep in mind when auditing
  multi-exception paths (`Async::all` discards every non-first child
  exception): those discards leak nothing the normal catch path does not
  already leak, so they are not a separate bug — the single fix is to give
  the thrown object an owner (catch-binding drop glue + a discard path for
  the un-caught/abandoned cases).

---

#### 4.1 Handles cycle of life (P1)

- **Codegen emits automatic `close()`/`release` at scope end**
  for non-escaping bindings to `Closeable` classes and to all
  handle-backed stdlib collections. Today every `new HashMap()`
  in a loop leaks structurally — the registry was killed in the
  raw-pointer migration, but bare `Box::into_raw` returns still
  require an explicit free that codegen does not emit. Extend
  the existing `defer` / cleanup mechanism to the `Closeable`
  trait.

- **Type / generation tagging on handles.** Today a handle is a
  raw `i64` pointer with no in-band tag. Wrong-`T` dispatch is
  prevented only by codegen emitting the receiver-typed FFI
  symbol. A double-`close` is silent UB. Options:
  - `struct Handle { tag: u16, generation: u16, ptr: usize }`
    packed in 64 bits — costs one mask per access, gains UAF
    detection.
  - Or a process-wide `HashSet<i64>` of live handles checked in
    `with` / `with_mut` until codegen scope-end emission lands.
  Pick one before exposing handles in user-defined classes.

## B. Features ✨

*Capacités langage / stdlib nouvelles. §3 (native→Axle) et §15 (chantiers audit) sont les gros chantiers stratégiques.*

### 3. Native → Axle migration (strategic)

The runtime-stability review framed the right line of partition:
**native = OS boundary, Axle = data structures and logic**. Today
native has overshot — collections, StringBuilder, even some
pure-algo modules (checksum, version) live in Rust. The strategic
chantier is bringing those back inside Axle's memory model
(escape analysis, arena, refcount, deterministic free). It is
gated on language extensions that don't exist yet.

#### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

#### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works;
  dynamic-size buffers + grow + memcpy need `axle_arena_allocate`
  / `axle_heap_alloc` callable from `.axle` source, with pointer
  arithmetic primitives.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
- **Heap array-local teardown — owning-element local arrays FIXED (commit in git log).**
  `promote_array_size` types every heap-backed array local `HeapOwned<elem>`,
  so `drop_insertion` registers it via `register_owned_object_cleanup` →
  `array_drops`. POD-element locals were always freed (`DropArray[libc,header]`);
  owning-element locals (`Shared<U>[]`, owned-class-with-dtor `[]`) now emit
  `FreeArray` with the per-slot cleanup (classified off the peeled element) when
  the buffer is the header-prefixed libc shape, balanced by a `RefcountInc` on
  each `arr[i] = shared` store (co-ownership) — drop-counter + anti-double-free
  corpus verified. **Remaining edges (memory-safe leaks / Phase 2):**
  - **Huge / header-less `ArrayRepeat` owning-element buffers** keep the
    cleanup-less `DropArray` and leak their elements — the unified
    tier+header+per-element teardown (add `element_cleanup` to `DropArray` and a
    tier-aware base free; no `HUGE_FREE` ABI const exists yet) is the remaining
    L effort.
  - **Value-position block tail store** (`{ …; arr[i]=p }`) pops an empty scope
    in `finalize_block_tail` (`walker_ops`) — owning locals in a block-tail
    position are never flushed (pre-existing, any owning local).
  - **`stack`-promoted class with a destructor** (`stack Holder()`) gets no
    `StackDtor`, so its array field + buffer leak (pre-existing).
  - **`removeAt` / `set` / overwrite** of a `Shared` slot needs a paired dec on
    the displaced element (Phase 2); the append path is sound.
- *Remaining surface-safety follow-ups:* (a) a named bounds-checked
  `Buffer` resource over `u8[]`; (b) induction-range bounds-check
  elision for dynamic `T[]` (parity with raw `unsafe` on provable
  loops).
- **`hashCode(t: T)` generic.** Without trait dispatch or
  reflection, hashing arbitrary `T` is impossible from pure Axle.
  Rust impls cheat via `Hash` impl per mono dim; Axle needs an
  equivalent (`trait Hashable { hashCode() }` with required
  implementation, or compiler-synthesised hash by mono dim).
- **`cfg`-like platform conditionals.** Cross-platform syscall
  bindings need `#[cfg(windows)]` / `#[cfg(unix)]` equivalents on
  the Axle side. Today the only path is doing platform branching
  inside a `axle_runtime::syscall` Rust wrapper.

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

#### 3.3 Migration state — what is pure Axle, what stays native

The "no language extension needed" tranche is fully migrated:
`core/{ascii,bits,bytes,checks,util}`, `text/{checksum,version,escape,
hashing,encoding}`, `io/path` (over the `axle_rt_*` fs shims) are pure
`.axle`; `native/core/` and `native/io/` each hold only their `mod.rs` —
`std/io` is pure Axle over `std/ffi/libc/fs` plus the `axle_libc_stdin`
runtime shim, declaring no `#[axle_native]` symbols of its own. Async
socket IO (`Socket.connectAsync/readAsync/writeAsync`, `ServerSocket.
acceptAsync`) lives in `native/net/async_io.rs`; there is no async
*file* IO (`readFileAsync` / `writeFileAsync` are not implemented —
correct any doc that claims otherwise: `native/mod.rs`'s group-layout
comment was one such stale claim, fixed in this pass).
Remaining native surface (~292 exports across 35 files) and why:

- `native/concurrent/` (threads, locks, channels, atomics, latches) —
  OS threads + parking_lot; stays native by design.
- `native/net/` (socket, http, dns, inet, timeout) — syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/system/` (process, env, cli, log, sysinfo) — OS boundary.
- `native/time/` (time, datetime) — clock syscalls + tz database.
- `native/numeric/` (math shims, random) — libm transcendentals ride
  `ffi/libm.axle`; the RNG stream is native state.
- `native/text/` (regex, text, uuid) — `json`'s validator migrated to
  pure Axle (`__jsonParse*` recursive descent over byte indexing in
  `axle/text/json.axle`; only `jsonF64ToString` stays native for exact
  IEEE-754 formatting) — proof that a pure-algorithm parser needs
  neither dynamic alloc nor generics, just recursion (already
  supported, `functions/edge_mutual_recursion_even_odd.axle`). `regex`
  is **not** a parallel case and is permanent-native by design (matches
  §15.6's verdict — an earlier draft of this entry called it "the next
  candidate once dynamic raw alloc + generics land", which overstated
  the gap and is corrected here): `native/text/regex.rs` wraps the Rust
  `regex` crate's full Thompson-NFA engine plus its Unicode
  property/case-folding tables — re-implementing that in Axle is not a
  bounded-buffer recursive-descent problem like JSON's validator, it is
  a second production regex engine, and dynamic alloc + generics alone
  would not make Unicode-correct character classes (`\p{L}`, case-fold
  matching) any less of a from-scratch undertaking. `text`'s remaining
  native primitives are Unicode/IEEE boundaries kept on purpose (see
  §3.3's stdlib-native-to-axle-migration recipe); uuid needs the random
  stream.
- `handles.rs`, `errors.rs` — the handle registry + exception plumbing
  every handle class shares.

Migration recipe (per module, when unblocked): re-implement in
`.axle` over `std/core/bytes` + `std/ffi/*` primitives, drop the
`native/*.rs` file, verify `build.rs::validate_coherence`, run the
module's compile_pass samples.

#### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::system::process.rs`,
`io/file.rs`, `net/socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

#### 3.5 Long-term enabler: lambdas

Per remaining.md v1 estimate: ~2 weeks. Anonymous fn + closure
capture struct, `captures: Vec<LocalId>` on `HirLambda`, dedicated
`EscapeCollector` walker. Unblocks:

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `Thread.start(runnable)` + `ThreadPoolExecutor.execute(task)`
  (today UOE because the Runnable callback ABI is missing)
- `ArrayList<T>.sort(cmp : (T, T) => i32)` — sort with a **custom comparison
  passed inline as a non-capturing lambda** (TS-style `(a, b) => i32`), instead
  of the default `sort()` order, driving the `compare`-shaped introsort with the
  user comparator. The method-overload machinery it needs now works on a generic
  stdlib class (see the `sort()` / `sort(dir : Sort)` overloads shipped), and
  non-capturing lambdas compile (the old "gated by E0700" note was stale — E0700
  only gates *capturing* closures). Remaining work: thread the comparator through
  a dedicated comparator introsort (the current introsort calls the `compare`
  builtin directly). Only capturing-closure comparators still wait on the E0700
  enabler.
- **`T[]` buffer as a by-value argument for any `T`.** Passing a `malloc<T>`
  buffer (typed `HeapOwned<T>`) into a `T[]` parameter is allowed only for `i8`
  (assignability rule `HeapOwned<i8> → i8[]`, `assignability/rules.rs:126-139`),
  because `HeapOwned<T>` is ambiguous — a multi-element buffer vs a single owned
  object (`new Cls()`) share the one wrapper. A distinct buffer type (or a
  length header propagated on the value) would let a `T[]` be borrowed as an
  argument for any `T`; the radix sort had to inline every pass for want of it.

#### 3.7 Pure-Axle (regular/heap) stdlib classes

A field-bearing stdlib class comes in two shapes, decided in
`hir_builder::stdlib_class::synthesize`:

- **Native handle class** — methods are `native fn` (`is_native`). `new C()`
  lowers to the native factory `__axle_stdlib_<stem>_C_new`, methods to
  `__axle_stdlib_<stem>_C_<m>(handle, …)`, the instance is an `i64` handle.
  (Collections, regex, locks, …)
- **Regular heap class** — at least one method has an Axle body
  (`is_native == false`, compiled into `stdlib.bc`). Not added to
  `stdlib_handle_classes`, so the instance is a heap struct pointer; `new C()`
  runs the standard `lower_alloc` + `invoke_ctor` path, and the ctor is an
  **extern Constructor** (`register_external_ctor`) bound to the `__ctor`
  symbol `stdlib.bc` exports. Methods need no special handling —
  `synthesise_native_fn` already emits the matching mangled extern, which the
  linker resolves against the compiled body. `StringBuilder`
  (`axle/text/text.axle`) is the first such class (UTF-8 byte buffer; samples
  `stringbuilder*.axle` cover basic / typed-append / chaining / UTF-8).

Two supporting points: (a) `axle_stdlib/build.rs::rewrite_stdlib_names`
mangles a non-generic `Class::__ctor` (`::` separator) through `mangle_method`
so the extern symbol matches; (b) `stdlib_class::type_ref::lower_type_ref`
collapses a doubled `HeapOwned` — a class name already resolves to
`HeapOwned(User)`, so a metadata `HeapOwned<Class>` return type must not stack
a second wrapper (else chained calls see `Class**`).

Caveat (teardown): a raw `i64`/`ptr` buffer field is not freed by
`synth_dtor` (only `T[]`/`HeapShared`), so such a class needs an explicit
`dispose()`/`close()` — same as the native handle it replaces. Generic
regular-heap stdlib classes (collections) are not yet wired — the ctor/method
mangling would need the generic-instance path; non-generic classes
(`StringBuilder`, the `io/*` classes) are supported.

---

### 5. Sema work

(Module-qualified import access — `use std::numeric::math; math::sqrt(2.0)`
— is shipped; closed items live in `git log`.)

#### 5.10 Flow-sensitive local reclaim — shipped; field reclaim still flow-insensitive 🟢

The owned-**local** reassignment reclaim is flow-sensitive: a per-slot
`Unique`/`Aliased` lattice solved with the kernel engine
`axle_sema_kernel::dataflow::forward_dataflow` over a HIR→CFG
(`drop_insertion::local_cfg`), so a local aliased early but freshly
reassigned since is reclaimed at the stores where it is uniquely owned
(`drop_insertion::local_flow`) — on top of the flow-insensitive floor
(`local_reclaim`), never removing a floor site. The CFG models linear / `if`
/ `while` / nested blocks and bails to the floor on anything else. Two
follow-ups remain:
- The **field** reclaim (`hir_passes::field_reclaim`) is still
  flow-insensitive (whole-program disqualification). A flow-sensitive field
  version could ride the same `forward_dataflow` + a whole-program CFG.
- The ownership `flow` walker (`hir_checks/ownership/flow/walk/`), which
  hand-rolls its own forward-lattice + branch-`meet` + loop fixpoint, is the
  natural second consumer of `forward_dataflow` — migrating it consolidates
  sema's dataflow on the one kernel engine.

#### 5.5 Type-test narrowing (`is T` pattern) 🟢

Source (folded) : sprint-01 sema checks audit, item A6.

Shipped. `x is T` narrows a class binding to the proven subclass the same
way `null_scope` narrows `x != null`: `type_propagate::propagate_from_condition`
reads the `is` type-check at an `if` / `while` branch entry and marks a
per-binding `TypeScope` (`hir_builder::type_scope`, keyed by
`TypeKey::Local`/`Param`); an identifier read consults it
(`expr::leaves::identifier::narrowed_read_type`) and carries the narrowed
type when the proof is a strict subclass, so `if (b is Dirt) { b.surface() }`
resolves against `Dirt` and a proven `b as Dirt` collapses to an identity
reinterpret. A reassignment clears the proof. Residual (deliberate non-goal):
a field / call-result receiver (`obj.f is T`) is not narrowed — it has no
stable identity across two reads without a purity proof on `f`, so only
`Local` / `Param` bindings are tracked.

#### 5.6 Match exhaustiveness beyond `bool`

Source (folded) : sprint-01 sema checks audit, item C9.

The exhaustiveness checker covers `Bool` and plain enums: a match on an
enum scrutinee names each uncovered variant (`match_not_exhaustive_enum`),
and a `Nullable<Enum>` scrutinee counts `null` as an extra obligation
(`match_expr::missing_enum_variants`). Residual: **enums-with-data**
(gated on PROP-045 — patterns would bind payloads) and **sealed class
hierarchies** for exhaustive catch arms (gated on RTTI dispatch + a
sealed-set closure analysis).

#### 5.7 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design (`assignability/mod.rs:82-91`).
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the native fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

#### 5.9 Async — remaining ergonomic & cooperative work

The single-channel exception model is landed: a bare `try`/`catch`
catches across an `await` (E0722 narrowed), and `Future.timeout(ms)`
throws `TimeoutException` on expiry — the only timeout form (no
value-on-expiry `orElseTimeout`). Docs:
[`transforms/async-exceptions.md`](../docs/sema/transforms/async-exceptions.md).
Open follow-ups:

- **`Future.catch(handler)` combinator** (requested). A NodeJS-style
  `.catch(fn)` that swallows a rejection and yields a default, as an
  alternative to `try`/`catch`. Blocked on first-class lambdas/closures
  (the handler is a function value) — see §3.5 lambdas. Until then,
  `try`/`catch` around the `await` / `.timeout()` is the idiom.
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).
- **Cancellation frees owned strings only** — a timed-out / cancelled
  frame frees its `AxleString` fields but not other heap values
  (`coro/consume.rs` teardown). Non-string heap held across a cancellable await
  leaks.

#### 5.11 Trait / generics surface — residual edges 🟢

The type-system refonte wired the trait / generics surfaces (landed work in
`git log`). The residual edges below remain (not blockers); they are kept as
**stable, non-sequential ids** so doc / sample cross-references stay valid.

**Still deferred.** Owned-trait representation (single-free of an escaping boxed
primitive, `String` boxing, `own`/`shared` trait-typed fields parse-only —
§5.11.5).

2. **Default trait method bodies — cross-crate residual edge.** Wired for
   static and dynamic dispatch (user-declared traits). Residual: **cross-crate
   / stdlib traits** — the default *body* lives on the AST `TraitDecl`, not in
   `stdlib_meta`, so a default on a trait loaded from metadata is not grafted
   (`has_default` reconstructs as `false`). Carrying default bodies through the
   blob is a larger schema change (serialise the lowered body, bump
   `stdlib_metadata` version); deferred, not a blocker (no shipped stdlib trait
   declares a default body).

5. **Primitive→trait coercion — escaping single-free residual.** Box-on-coercion
   is wired at every primitive→trait slot. Residual: an escaping heap box
   reached through a *trait-typed binding* is **conservatively leaked**
   (memory-safe), because a trait-typed binding is a borrow-view neither
   `drop_insertion` nor `synth_dtor` claims. True single-free under escape needs
   an **owned-trait representation** (`own D` / boxed-trait); `String` stays
   excluded from `is_boxable` until then (an escaping boxed `String` would
   use-after-free its buffer).

Note: `dyn Trait` is a clarity marker over the RTTI path today (no real
fat pointer); that is a deliberate impl note, not a bug — see
`sema/typing/traits-and-generics.md`.

#### 5.12 Overload resolution — no ambiguity detection 🟢

Source (folded): sprint-11 expr-call-dispatch audit (S3).

`resolve_overload` (`hir_builder/expr/dispatch/calls/resolution.rs`) now
scores candidates (exact `<` numeric-widened) and picks the tightest, but
when two overloads tie on score the **first by declaration order wins
silently** — no ambiguity diagnostic. A genuinely ambiguous call (two
equally-specific overloads both accepting the args) should be an error,
not an order-dependent pick. Deferred: low priority (no shipped code hits
it; the corpus has no type-based overload set), but a real diagnostic gap.
Fix when overloading gets first-class corpus coverage: emit an "ambiguous
call" error when ≥2 candidates share the minimum score.

---

#### 6.1 LLVM-EH stricte (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

Polling follow-up:

- ✅ **`memory(read)` on `axle_has_exception` — LANDED.** The former
  "blocked on inkwell exposing a typed `memory(read)` builder" note is
  stale: the effect is emitted through the kernel's typed
  `apply_fn_memory_effect` (LLVM's structured replacement for the pre-16
  single-bit `readonly` fn enum), not the legacy enum. The
  `runtime_attrs` catalog stamps `axle_has_exception` (and
  `axle_current_exception_class_id`) `nounwind` / `nofree` / `nosync` /
  `willreturn` / `memory(read)`, so LLVM can CSE and hoist the poll out
  of loops. Guard: `runtime_attrs::tests::exception_pollers_are_readonly`.
  (LLVM-EH stricte above remains blocked on inkwell funclets — an
  independent, external gate.)

### 8. SIMD — shipped surface + follow-ups

The SIMD subsystem is landed end-to-end (`.claude/docs/simd/README.md`
status table, all ✅): `HirType::Vec` + the `f32x8`-family type names,
method-surface dispatch in three forms — value receiver
(`v.sum()` / `v.fma(b,c)` / `v.store(buf,i)` / `v.lane(k)` /
`v.withLane(k,x)` via `dispatch_vec_instance`), index sugar `v[k]`, and
the producer/static form (`f32x8.splat` / `load` / literal +
`f32x8.sum(v)` alias) — covering `splat` / `fma` / `sum` / `max` /
`min` / `select` / `shuffle` / `load` / `store` / `eq` / `movemask` /
`lane` (extract) / `withLane` (insert) + the literal constructor;
vector `+ - * /` with the lane-wise div/mod guard, `@vectorize` /
`@unroll` hints + heuristic `loop_unroll` stamping, the sema-side
`auto_vectorize` rewrite, and the `__axle_simd_init` runtime CPU
dispatch (Baseline/V2/V3/V4).

Open follow-ups:

- **Runtime kernels beyond floats** — the dispatch-table kernels
  (FMA + `sum`/`max`/`min`) cover `f32x4/f32x8/f64x2/f64x4`; integer
  reductions lower through LLVM intrinsics directly (fine), but a V4
  (AVX-512) kernel tier is unexercised in CI.
- **`@assume_no_alias` directive** — `@vectorize` / `@unroll` ship; a
  user-pinned no-alias hint (→ `!alias.scope` metadata) is not parsed.
  Ties into §6.3 A-2.
- **`auto_vectorize` coverage growth** — the pass is gated to affine
  same-index element-wise loops; its not-covered list lives in
  [`simd/auto-vectorize.md`](../docs/simd/auto-vectorize.md).
- **`array_idioms` × `uninit_alloc` redundant calloc** — `array_idioms`
  (`run_pre_check`) canonicalises a non-zero exhaustive fill loop into an
  `ArrayFill` before `uninit_alloc` (`run_post_check`) can flip the
  preceding zero-`ArrayRepeat`'s `uninit_ok`. The follow-up is then an
  `ArrayFill`, not a `ForOf`, so `uninit_alloc` no longer matches it and
  the buffer keeps its calloc — a full `memset(0)` followed by the
  `ArrayFill`'s `memset` over the same memory (one redundant traversal,
  never a correctness fault). Recover it by folding `uninit_ok = true`
  on the decl in the same step that emits an exhaustive `ArrayFill`
  (a `flip_uninit_before_full_fill` peephole). Documented in the
  `array_idioms` module `//!`; correctness locked by
  `compile_pass/arrays/s08_zero_alloc_then_full_fill.axle`.

---

#### 11.2 Stdlib modules outstanding

*Re-audited against the current tree — most bullets below predate the
actual shipped surface. Corrected per-module:*

- **IO — shipped, one gap remains.** `trait InputStream` / `OutputStream`
  (`axle/io/io.axle`) + concretes `File` / `FileInputStream` /
  `FileOutputStream` / `ByteArrayInputStream` / `ByteArrayOutputStream` /
  `BufferedReader` / `BufferedWriter` / `PrintWriter` / `Scanner` all ship;
  a `fn drain(s : InputStream)` dispatches polymorphically against any
  concrete stream today (trait dispatch on a *by-value trait parameter*
  works — the outstanding gap is narrower: **`BufferedInputStream` /
  `BufferedOutputStream`** (wrapping *any* `InputStream`/`OutputStream`,
  not just a file) need a trait-typed `own`/`shared` *field*, blocked per
  the entry above (§2 "`own`/`shared` trait-typed fields are parse-only").
- **Net layer — shipped except the enum.** `class InetAddress`,
  `HttpRequest`/`HttpResponse` builders + `HttpClient.send(req)` all ship
  (`axle/net/net.axle`). `HttpRequest.setMethod` still takes a free-form
  `string`, not `enum HttpMethod` — blocked per the "Enum modernization"
  entry above (native-handle-class declaration-side lowering).
- **Concurrent — partially shipped.** `ThreadPoolExecutor` / `Executor`
  trait / `ReentrantLock` / `Condition` / `AtomicI32` / `AtomicI64` /
  `AtomicBoolean` / `CountDownLatch` ship (`axle/concurrent/concurrent.axle`).
  Still missing: `Executors` factory, `AtomicReference<T>` (gated on
  generics + a reference-typed atomic slot), real `Thread.start(Runnable)`
  (gated on closures, §3.5).
- **Date / time — `LocalDateTime` shipped, `ZonedDateTime` not started.**
  `LocalDateTime`-equivalent formatting/component/arithmetic functions over
  `i64` millis ship (`axle/time/datetime.axle`, Hinnant's algorithm, no
  chrono dep) — `DayOfWeek` stays deferred (§2, low value vs the 7-branch
  facade boilerplate). `ZonedDateTime` (timezone-aware) not started.
- **Process spawn — shipped.** `class ProcessBuilder` (command/args/env/
  redirect) + `class Process` (`waitFor`/`exitValue`/`destroy`/streams,
  `Closeable`) both ship in `axle/system/process.axle`.
- **Boxing wrappers — shipped, all six, named after Axle's primitives
  not Java's.** `class I32` / `I64` / `F64` / `Bool` (`axle/text/boxing.axle`)
  ship with `MIN`/`MAX` bounds + `parse`/`parseWithBase` static overloads
  (overload resolution on a stdlib class already works — that gate is
  closed). `String`/`StringBuilder` ship in `axle/text/text.axle`. `Float`
  (f32) and `Char` now ship too (`axle/text/boxing.axle`) — the "FFI ABI
  gaps" framing that previously blocked them was stale: `f32` already
  lowers to a real LLVM type with unconditional `as f32`/`as f64` cast
  support (no native f32 FFI boundary needed), and `char`↔`i32` reuses the
  same same-width pointer-reinterpret idiom `F64`'s bit-pattern constants
  already exercise (`&slot as ptr<i32>` — `char` and `i32` are both 4-byte
  slots) rather than a dedicated compiler cast rule. Both are pure Axle, no
  native shim; see `stdlib/text.md` for the shipped surface. Guard:
  `tests/samples/compile_pass/stdlib/text/boxing_float_char.axle`.
- **`std/json` — validate is now pure Axle** (migrated off native,
  `axle/text/json.axle` `__jsonParse*` recursive descent over byte
  indexing; only `jsonF64ToString` stays native for exact IEEE-754
  formatting). Still no value/type model (validate-only) — a `JsonValue`
  tree needs the same dynamic-alloc + generics enablers as §3.2.
- **Modules à venir** (non démarrés) — `std/crypto`, `std/db`.
- **`Result<T, E>`** Rust-like — pas urgent (`T?` couvre 80%).

### 19. Multi-crate / workspaces — follow-ups

Rust-style multi-crate landed: `axle.toml` `[workspace] members` +
`[package] kind = "bin"|"lib"`, the crate dependency graph
(`axle_project::workspace`, cycle-detected + topo-ordered),
`resolve_workspace` (per-crate merge keeping cross-crate `use`),
`axle_sema::analyze_workspace` (per-crate namespace via the IdTable
`base`/`local` split, `ExportTable` for `pub` visibility, cross-crate
`use dep::Item` + qualified `dep::item(..)`, crate-symbol mangling
`__axle_crate_<crate>_<item>` for non-root crates), `axle build` workspace
path, `axle new --lib`. Two crates may declare the same bare name; E0036
(item not found) / E0028 (item not `pub`) gate cross-crate references.

Open follow-ups (none blocking):
- **LSP cross-crate** (Phase 6, deferred): the LSP per-file model
  (`axle_project::unit` / `model::build_unit`) still folds cross-crate
  `use` in with `keep_cross_crate=false` (blanked), so hover/completion
  resolve **within** a crate but not across the boundary. Needs the
  workspace graph + `ExportTable` threaded into the span-preserving unit
  builder. No regression today — cross-crate editor resolution simply
  isn't offered yet.
- **Qualified cross-crate *type* without `use`** (`dep::Type` in type
  position): only the `use dep::Type;` form resolves cross-crate types
  today; the inline qualified-type path falls through to E0014. Wire it
  in `types::resolve_named` via `ctx.resolve_crate_item` when a path
  root is a dep alias.
- **E0026 (unknown crate alias)**: retired before landing — an unknown
  `use foo::x` root falls back to the opaque-import path and a qualified
  `foo::x()` to callee-not-callable. Re-introduce a dedicated diagnostic
  if the fall-through proves confusing in practice.
- **Stdlib `use` aliases are workspace-global** in a multi-crate build
  (the `base` view is shared): `use std::io::println as p` in crate A
  makes `p` visible in crate B too. Benign (same stdlib everywhere); make
  per-crate if it ever bites.
- **git / registry dependencies**: `Dependency` is path-only; the enum is
  shaped for future `git`/registry sources + SemVer resolution.
- **Java-style visibility deprecation**: `public`/`private`/`protected`
  still parse (mapped to the same `Visibility`); migrate samples to `pub`
  and eventually drop the Java keywords.

> Ownership note (for the next pass): of the follow-ups above, the
> resolution gaps — qualified cross-crate *type* without `use`, the
> retired E0026, workspace-global stdlib `use` aliases — are **sema**
> work (`axle_sema::types::resolve_named` / the IdTable `base`/`local`
> split), not `axle_project`. The genuinely `axle_project`-side items are
> the two design-heavy ones: `git`/registry `Dependency` sources (needs a
> fetcher + SemVer resolver, not a bounded patch) and the Java-visibility
> deprecation (parser + sample migration). No bounded `axle_project`-only
> fix was outstanding in this pass.

---

### 15. Audit-driven strategic chantiers

Large multi-week initiatives surfaced by `.claude/audit/sprint-0{1,2,3,4}/`
that have detailed plans on disk but no implementation yet. Each
bullet is a *chantier*, not a one-off task — pick the audit doc
when starting one for the full algorithmic plan.

> **Sous-chantiers répartis par catégorie** (numéros stables) : **15.1 / 15.4 / 15.5 / 15.6** (features) restent ici ; **15.2 incremental build** + **15.3 fuzzing** → Partie E (Tooling) ; **15.7 LSP taxonomy** + **15.8 sema↔codegen contract** → Partie D (Refactor) ; **15.9 perf catalogue** → Partie C (Perf).

#### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source (retired) : `.claude/audit/exceptions/AXLE_CAPTURE_README.md`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `!` error set
(consumes the set, so callers don't need their own `!` clause).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

**⚠ Design decision required before any HIR/codegen work — this
chantier contradicts the shipped language model.** `docs/language.md`
(Philosophy + the Exceptions section) now states the settled position:
`Option` is `T | null` and `Result` is `T ! E`, both **surface
spellings over the polling exception machinery, not first-class value
types** — "no `Result<T, E>` / `Option<T>` types are synthesised by
sema". `expr!`-capture requires the opposite: a real `Result`/`Option`
*value* the outcome is stored into, i.e. new `HirType` value-type
variants. So the chantier is a language-design reversal, not a pure
addition. It must not be implemented until someone re-decides that Axle
grows value-level `Result`/`Option`; if the settled "spellings only"
position holds, this chantier is closed as *won't-do* and the `expr!`
surface stays reserved-and-rejected (below).

**Groundwork landed (parser reserves the surface).** The `expr!`
postfix is now recognised and rejected with a signposted diagnostic
instead of the generic "expected `;`" a bare trailing `!` produced.
Prefix `!` (logical not, consumed in `parse_prefix`) and `!=` (a single
`NotEqual` token) are untouched; a `Token::Not` reaching the postfix
loop is always a trailing `!`.
- `crates/1-frontend/axle_parser/src/expressions/mod.rs` — postfix-loop
  guard on `Token::Not` → `error_hint(ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED,
  HINT_POSTFIX_BANG_CAPTURE)`, span on the `!`.
- `crates/1-frontend/axle_parser/src/messages.rs` — the two message
  constants.
- `tests/samples/compile_fail/error_model/capture_bang_unsupported.axle`
  (`// EXPECT_ERROR: PARSE`) + four parser unit tests in
  `expressions/tests.rs`.

Confirmed no `.axle` sample or stdlib file uses a postfix `!` on an
expression, so the reservation regresses nothing.

**Full implementation trace (when/if the design reversal is approved).**

1. **Lexer** — no change. `!`→`Token::Not`, `?`→`Token::Question` already
   exist; `expr!` is a parser-level postfix, not a new token.
2. **Parser** — replace the reservation with real production: in the
   `parse_expression_bp_inner` postfix loop, on a trailing `Token::Not`
   emit `ExpressionKind::Capture(Box<Expression>)` (new AST variant in
   `axle_ast::expression::mod.rs`, next to `TryPropagate`/`CatchExpr`).
   Binding power: postfix-tight (like `?`), tighter than any infix, so
   `f()! + 1` captures `f()` only. Reject a `Capture` whose inner cannot
   throw at sema, not parse (the parser cannot know the error set).
3. **HIR data** — add `HirExprKind::Capture(Box<HirExpr>)`
   (`axle_hir::expr::mod.rs`) and the two value types
   `HirType::Result(Box<HirType>, Box<HirType>)`,
   `HirType::Option(Box<HirType>)` (`axle_hir::ty::mod.rs`). Each new
   `HirType` variant must be threaded through the exhaustive siblings:
   `ty/classify.rs`, `ty/dimension.rs` (layout: a `Result` is a tagged
   `{ i1 tag, union<T,E> }`; an `Option` reuses the `Nullable` layout or
   a `{ i1, T }` tag), `ty/peel.rs`, `ty/tier.rs`, the `HirVisit*`
   walkers, `build/type_id_rewrite.rs`, and — schema-breaking — the
   `stdlib_metadata::HirTypeRef` mirror (append variants at the end,
   bump `CURRENT_SCHEMA_VERSION`, add the `HirType↔HirTypeRef`
   conversions).
4. **Sema** — a new `hir_builder/expr/ctrl/capture.rs` lowerer for
   `ExpressionKind::Capture`: (a) lower the inner expr; (b) read its
   effective error set (the callee's `HirFunction.throws`, or a direct
   `throw`'s class) — reuse the `may_throw` / `throws` plumbing already on
   `HirFunction`; (c) if empty, E-code "capture of an infallible
   expression" (nothing to capture); (d) stamp `expr.ty =
   HirType::Result(inner_ty, error_ty)` where `error_ty` is the join of
   the error set (single family → that class; several → a common
   supertype or a synthesised sum, which is where PROP-045 enums-with-data
   is needed). The capture **consumes** the error set: the enclosing
   function no longer needs those families in its own `!` clause, so the
   E0005 non-silence check (`hir_checks/exception_check.rs`) must treat a
   `Capture` as a catch-scope boundary for its inner families (push the
   captured set, pop after). This is the one shared file with the
   exception-ownership world — coordinate.
5. **Codegen** — `HirExprKind::Capture` gains a dispatcher arm
   (`hir_codegen/expr/dispatcher.rs`, exhaustive) routing to a new
   lowerer that reuses the try/catch landing-pad machinery
   (`hir_codegen/exceptions/**`, owned by another agent): emit the inner
   call under a poll/landing-pad, on the ok-path store `{ tag=Ok, value }`
   into the `Result` slot, on the caught-path store `{ tag=Err, exc }`.
   No re-derivation — the error set and result type are read off the
   stamped `expr.ty` (CONV-001).
6. **Stdlib** — `axle/core/result.axle` + `axle/core/option.axle` giving
   `isOk`/`isErr`/`unwrap`/`map`/…; these need `match` sub-patterns
   (PROP-047) to destructure the tag safely.
7. **Tests** — promote the `compile_fail` reservation sample to
   `compile_pass` capture samples (ok-path value, err-path capture, error
   set consumed so the enclosing fn needs no `!`), a `compile_fail` for
   `Capture` of an infallible expr, and a cross-pass invariant that a
   captured error set no longer triggers E0005.

Overlap: step 4 (E0005 catch-scope) and step 5 (landing-pad) touch the
exception machinery owned by the exception-ownership agent — the shared
files are `hir_checks/exception_check.rs` and `hir_codegen/exceptions/**`.

#### 15.4 Async follow-ups — reactor, scheduler, lifted gates

The two-world surface is shipped: `spawn` → `Task<T>` (`.join()` /
`.isAlive()`), `async fn` → `Future<T>` (`await`), real coroutine
state machines (`hir_passes/async_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- ~~Reactor / event loop + non-blocking IO~~ — SHIPPED, and the
  `poll(2)` O(n) scan is now retired: the reactor waits on the OS
  event queue via the `polling` crate (epoll / kqueue / event ports /
  IOCP behind one API — `concurrency/io_poller.rs`), so a park wakes on
  only the fds that fired and `advance_io_round` attempts only those —
  **O(ready)**, not O(pending). This closed the C10K collapse the
  `poll(2)` reactor hit: `tests/http_server` at concurrency 1000 went
  1 800 → 24 750 rps (×13.4, ITERS=1000 sweep), neutral below. The old
  per-round drain-all + per-park pollfd rebuild + readiness discard are
  all gone (persistent oneshot registration: arm on register, re-arm on
  `WouldBlock`, disarm on settle/cancel). Windows is now a real IOCP
  reactor (was a `WSAPoll`/offload fallback). Guard: async corpus +
  `axle_runtime` unit tests green; `strace` shows `epoll_pwait`/`_ctl`,
  no `poll`. Remaining refinements: the offload pool is fixed at 4
  workers (`OFFLOAD_POOL_SIZE`) — size to `available_parallelism()`;
  and the single event-loop thread caps CPU-bound throughput at one
  core — a multi-loop model (thread-local `TaskTable` + per-thread
  reactor, N loops over `SO_REUSEPORT`) is the next lever, see §15.4b.
- **Lift the MVP structural gates** as the machine grows: E0721
  awaits-in-loops (needs CFG-level state conversion), E0722
  await-in-try/defer/synchronized (needs suspension-aware cleanup
  scopes), E0724 spawn-of-async (thread + coroutine composition).
- **Unbounded awaited-recursion accept loop leaks frames.** The
  documented E0721 workaround (`async fn serve() { await accept();
  ...; await serve(); }`, no base case) never releases a parent's
  frame until its recursive callee resolves — for a real "forever"
  server this is an unbounded frame chain, one per historical
  connection, for the process's lifetime. Needs either a tail-call-style
  frame reuse for self-recursive async fns (mirror of `self_tail_call`
  TRE for the sync world) or an explicit doc caveat against using this
  pattern for a long-running service until measured.
- **No in-process multi-core async scheduler.** The whole async world
  (`TaskTable`, handle counter, scheduler) is one global `Mutex`-guarded
  structure; there is no work-stealing / per-core sharding design in
  progress. `spawn` (true OS thread) is the only path to using more
  than one core, and it cannot target an `async fn` (E0724) — the two
  worlds do not compose today.
- **Awaits inside lazy operands** (`&&` / `||` / `??` rhs, ternary /
  match-expression arms): `normalize` deliberately does not hoist
  through short-circuit positions; gate or implement.
- **Eager-IO short-circuit** — when `register_io_eager` resolves an IO
  instantly (loopback sockets, data already buffered), the state machine
  still yields back to the event loop and costs a full extra round before
  state_n+1 can consume the result. Root cause: the codegen always emits
  "call IO, transition to state N+1, return" — it never checks "is the
  IO already done? if so, continue inline". Fix: in `async_lowering`, if
  the IO future handle points to a Done entry at the re-entry guard site,
  elide the yield and fall through to the consuming state. This would
  reduce `await`-overhead from 2 rounds to 0 for instantly-resolved IOs,
  the dominant cost in the HTTP bench (3 IOs per request × 2 rounds = 6
  event-loop rounds that could be 0). Tracked because it requires a
  sema+codegen change, not a runtime change.
- **Liveness-minimised frames** — `async_lowering/frame.rs` hoists
  every local; a first-use..last-use vs await-position interval walk
  shrinks the frame (trait ready: `frame_resident` set).
- **Cancellation / drop of an unconsumed handle** — a never-awaited
  Future leaks its frame, a never-joined Task its join handle (same
  contract; documented).
- **Sharpen `may_throw`'s conservative Await taint** — exception marshaling
  across spawn threads now propagates (worker→joiner via the `StashedException`
  join payload), so the residual is only the over-broad Await taint in the
  `may_throw` analysis.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **`SOCK_NONBLOCK` is Linux/BSD-only** (`net/async_io_sys.rs`, behind
  `#[cfg(unix)]`): would fail to compile on Apple targets. macOS is not a
  CI target today (Linux + `x86_64-pc-windows-gnu`); when it becomes one,
  switch to `socket(2)` + `fcntl(O_NONBLOCK)` (portable POSIX).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Task<T>`/`Future<T>`; `HirAwaitTimeout` could carry
  an `AwaitRuntime` (it is Future-only today); `lower_async` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them).

#### 15.5 Syntax coherence sweep (85 propositions)

Source : `.claude/audit/sprint-03/SYNTAX_COHERENCE_18_06_2026.md`
§9 catalogue. 26 P0 + 33 P1 + 26 P2/P3 propositions. Shipped by the
concurrency-coherence pass: PROP-017 (the async surface is now real,
not spec-only), PROP-059 (dedicated `spawn builtin` E0713 message);
PROP-068 (async lambda parsing) stays gated on closures. P0
highlights :

- PROP-001 : rename `boolean` → `bool` everywhere (lexer, parser,
  AST, HIR, stdlib `.axle`, samples, docs).
- PROP-002 : adopt `T?` nullable suffix at parser, drop `T | null`
  shape from samples.
- PROP-003 : remove C-style function declaration (type-first, only
  `fn` and `native fn` survive).
- PROP-004 : remove `for-in`, keep only `for-of`.
- PROP-011 : ~~enforce `abstract class` not instantiable~~ — obsolete:
  the `abstract` keyword was removed (E0022-E0025 retired); contracts
  go through `trait`.
- PROP-019 : remove `unset` keyword (no longer in spec).
- PROP-021 : reject top-level globals (E0706).
- PROP-024 : reject `string + null` strict.
- PROP-040 : visibility for top-level fn/class/method.
- PROP-048 : add missing compound assigns (`<<=`, `>>=`, `&=`,
  `|=`, `^=`, `??=`, `&&=`, `||=`).
- PROP-049 : extend `?.` to call/index (SafeMethodCall,
  SafeIndexAccess).
- PROP-052 : parse `fn(T) -> R` type for first-class functions.
- PROP-057 : module-qualified `use` (= §5.1 here).

Each proposition is independent unless marked otherwise ; the
audit table includes the suggested prompt and tests to touch.

#### 15.6 Stdlib Rust→Axle migration — detailed plan

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link_name` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/{math,random}`, `time/{time,datetime}`,
`system/{cli,env,log,process,sysinfo,system}` — each migrates onto the
§3.4 syscall layer when reached. Permanent-native (design decision, not
pending): `regex`, `concurrent/*`, `net` resolution, RNG global state,
`handles.rs` / runtime.

## C. Perf ⚡

*Gains de débit ; sains par omission aujourd'hui (aucune régression de correction).*

#### 6.0 Métadonnées LLVM — les leviers bloqués côté moteur

Trois faits que `axle_sema` prouve déjà n'ont **aucun véhicule LLVM
atteignable depuis `axle_codegen`**. Chacun est bloqué sur une primitive
absente, pas sur une preuve absente.

- **`range(iN lo, iN hi)` en attribut de paramètre de site d'appel
  (LLVM 19+).** C'est le seul véhicule *sain* pour un intervalle
  flow-sensible : il est porté par l'appel, pas par la définition de la
  valeur, donc il ne survit pas à un hoisting comme le ferait un `!range`
  sur un load. Le fait existe (`CallEffect::arg_range`, aujourd'hui
  annoncé par deux `icmp` + deux `@llvm.assume` dans `expr::args`) ;
  l'attribut le rendrait gratuit. **Bloqué** : c'est un attribut
  ConstantRange (`LLVMCreateConstantRangeAttribute`) — inkwell n'expose
  que `create_enum_attribute` / `create_type_attribute` /
  `create_string_attribute`, et `AttrKind` n'a pas de variante `range`.
  Débloquer demande un ajout au kernel **et** un accès llvm-sys.
- **`align(n)` en position retour.** Le fait est le même que celui déjà
  projeté sur les paramètres (`AbiLayout::abi_alignment` du pointee).
  **Bloqué** : le kernel expose `apply_param_align` /
  `apply_call_param_align` mais pas `apply_return_align`, et
  `ReturnAttrPlan` ne porte pas de champ d'alignement.
- **`!range` sur un tag d'énumération** (le levier table-de-saut que le
  doc-comment de `range_md` promet). **Bloqué par la représentation, pas
  par un fait** : un enum se charge comme le struct `{ iN }` complet et
  le tag en sort par `extractvalue` — or LLVM n'accepte `!range` que sur
  un `load` / `call` / `invoke`. Il faudrait charger le tag par un
  `struct_gep` + `load` dédié pour que la métadonnée ait un porteur.

Ce qui reste **volontairement non émis**, et pourquoi : `!alias.scope` /
`!noalias` scopés et `!llvm.loop.parallel_accesses` (aucune passe sema de
disjonction ni d'analyse de dépendance portée par la boucle — une
assertion fausse y est le pire miscompile du catalogue) ; `hot` (aucun
écrivain, pas de jumeau de `cold_fn`) ; `!callees` (exige un ensemble de
callees *prouvé complet*, sinon dévirtualisation vers le mauvais callee).

#### 6.1 Tier arène — élargir la promotion du graphe possédé (Phase 3)

Le cas dominant (conteneur qui possède ses enfants) est promu par inlining
de ctor. Restent, **chaque cas à mesurer isolément** avant de garder :

- **Transitivité.** Un enfant qui est lui-même un conteneur possédant est
  exclu par le gate `ctor_inline` (il refuse un enfant à dtor : promu en
  arène il fuirait ses propres enfants). L'inliner récursivement.
- **Branches conditionnelles** moins conservatrices — aujourd'hui chaque
  branche `if` / `match` frame-escape (`escape/arena`).
- **Éléments de conteneurs** dont le type est une classe dtor-less /
  synth-only.

**Hors périmètre, et pourquoi.** Une valeur qui échappe la frame ne peut
jamais être arène (le rewind la libère) : `toString()`, concat de strings,
tout retour. Collections natives = handles `i64` opaques à l'escape (§3.1).
Là où la pile suffit, la pile gagne — la passe pile tourne d'abord.

#### 6.1b Tier arène — dette résiduelle

- **`axle_arena_reset` (free-all) est du code ABI mort.** Codegen ne
  l'émet plus ; seuls le fuzz target et un test runtime l'appellent. Le
  retirer réordonne `InternalRole` (l'ordre des variantes **est** le
  format bincode de `stdlib_meta.bin`), donc : bump de
  `CURRENT_SCHEMA_VERSION` + régénération du blob. Volontairement hors du
  commit de sûreté.
- **Deux curseurs sur les mêmes octets.** `ArenaChunk::legacy_cursor` sert
  `axle_arena_allocate`, le bump inline avance `@axle_arena_cursor`, et
  `axle_arena_alloc_slow` remet `legacy_cursor` à 0 en donnant un chunk au
  chemin inline. Mélanger les deux chemins sur un même chunk ferait aliaser
  deux allocations. Inatteignable aujourd'hui (aucun site codegen n'appelle
  `axle_arena_allocate`), mais c'est un piège armé : à traiter avec §3.2,
  qui veut justement exposer `axle_arena_allocate` au `.axle`.

#### 6.2 Sema → HIR enrichment (move decisions out of codegen)

The "sema decides, codegen reads" contract (CONV-001) holds: every
divergeable fact (nonnull on params / field loads / local loads,
auto-vectorize / loop hints, `tail_position` via `CallEffect`) is
sema-stamped and read off the field; the per-callee facts (`purity`,
`termination`, `arena_usage`, `throws`) are program maps read at
declaration time, not call-node facts.

The residual leaf-classification facts — TBAA leaf
(`optimization/metadata/tbaa/`), pointer alignment, Bool/Char range — are
matched on `&HirType`/the registered layout but are a pure total function
of the type (no competing sema decision), so there is nothing to diverge
today. Path-aware struct-field TBAA (per-`(TypeId, field offset)` access
tags, clang's struct-path scheme) is landed codegen-locally in
`tbaa/plan.rs`: the offsets come from the same `TargetData` oracle the
field GEPs use, so the tag can never claim an offset the GEP disagrees
with. The remaining "sema decides" win is scoped `noalias` (§6.3): once
an aliasing analysis stamps disjoint-provenance facts, stamp an
`AliasScope` on the access nodes and thread it to
`typed_load`/`typed_store`.

#### 6.3 LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS)

Three high-value annotations missing from codegen's emission path:

- **`allocsize` / `allockind` / `alloc_family` on allocators**
  (A-23). Stamp on `axle_arena_alloc_slow`, `axle_shared_alloc`,
  `huge_alloc`, `huge_calloc`, and libc-backed variants. Unlocks
  malloc-like CSE / DCE / hoist. Expected +1–3% at -O2.
- **`!dereferenceable` on the remaining load sites** (A-18, residual).
  `!align` is stamped on every pointer-valued `typed_load` and
  `!dereferenceable` on class field-pointer loads (`dereferenceable_md.rs`);
  the residual is array-indexing element loads and parameter dereferences,
  which still carry no `!dereferenceable`. Expected +1–2% at -O2.
- **`!alias.scope` / `!noalias` scoped metadata** (A-2). Intra-fn
  alias scope on distinct `calloc` / `arena_alloc` results so LLVM
  can vectorise loops over independent buffers without falling
  back to runtime checks. Expected +1–3% on matmul / GEMV.
  Open, gated on infrastructure: a wrongly-emitted `!noalias` is a
  miscompile `module.verify` does not catch, so this needs a real
  per-pointer alias oracle (the missing intra-fn provenance analysis)
  before any scope is stamped — not a metadata-only change. Return-
  position `noalias` (the fact the ownership system already proves)
  is the shipped subset; the scoped-load version waits on the oracle.
- **`nofree` on user functions provably non-freeing** (B-7).
  **Landed.** `hir_analyses::nofree` raises `PurityInfo::no_free` on
  every user function whose transitive callee set contains no
  `axle_arena_reset` / `axle_shared_free` / `axle_string_free` /
  `axle_mutex_destroy`; it runs after `purity` + `arena_usage` (both
  named in `requires`) and reads their whitelists. Codegen stamps the
  `nofree` LLVM attribute in
  `functions/declare.rs::apply_purity_attrs` (`info.no_free`). The
  call-graph propagation and the `arena_usage` correctness dependency
  are documented on the schedule row.
- **`memory(...)` / `willreturn` on pure native decls.** The
  purity pass (`hir_analyses/purity`) only classifies user
  functions (it needs a body), and `declare.rs::apply_purity_attrs`
  early-returns on `is_native` — so every `native fn` (the libm
  bindings, the pure string readers `axle_string_byte_len` /
  `stringByteAt`) carries only `nounwind`, never `memory(readonly)`
  / `memory(none)` / `willreturn`. That blocks CSE / LICM /
  const-fold across the call. Fix : a sema-side whitelist stamping
  `PurityInfo` for the faithful-pure native symbols (`sin` / `cos`
  / `exp` / `pow` as `memory(none)`, the string readers as
  `memory(read)`), read by `apply_purity_attrs` once the
  `is_native` early-return is dropped. Soundness note : an attribute
  that lies about a native's effects is a miscompile `module.verify`
  does NOT catch, so the whitelist must be per-symbol and
  conservative. Measured ROI at -O3 on the string / math benches is
  ~0 today (append / int are memcpy-bound, math is
  transcendental-bound — the surviving pure calls sit off the hot
  path), so this is a metadata-honesty cleanup, not a throughput
  lever.

Full LLVM-emission catalogue folded into this section (the sprint-01
snapshot it came from is retired — most of its findings had already
landed; the open long tail lives here).

#### 6.4 Codegen perf (open)

Medium difficulty, real gains:

- `!alias.scope` / `!noalias` metadata on distinct calloc
  results — extends Opt A. Gain: matmul vectorisable even when
  LLVM-O2 hesitates.
- **Loop strength reduction at sema** — detect
  `(loop_var * const) + invariant`. Gain: **20-40%** on matmul /
  Pascal / GoL at -O0. ~1 day in sema.
- **Stack-promote fixed-size arrays** — extend
  `escape::promote_stack_allocations` to `HirArrayRepeat ≤ 4 KB`
  that does not escape. Gain: **20-30%** on temporary arrays.

Multi-day:

- **True mem2reg sema-side** — phi-node SSA construction at the
  header of each loop. **The** big bottleneck at -O0. Expected
  gain **2-3×** on the O0/O2 ratio.
- **Const propagation HIR-side** — propagate literals through
  locals.
- **Inline expansion non-trivial** — extend `inline_trivial` to
  2-3 statement bodies.

HIR optimisation passes (open long tail; the sprint-01 snapshot this
was folded from is retired) :

- **Dead-store elimination (DSE)** (§A.1). Suppress stores
  immediately overwritten without intervening read while
  preserving side-effecting RHS. Gain : +1–3%.
- **Cross-statement const propagation** (§A.5). Propagate
  `let x = 5; let y = x + 3` so `y` folds to `8` at sema time.
  Gain : +2–5%.
- **CSE — beyond intra-block** (§A.9/A.10). Intra-block pure-arith CSE
  ships (`hir_passes/cse`); open: memory-read CSE behind an invalidation
  table, and cross-block / dominator-based CSE (→ GVN, needs liveness
  across block boundaries).
- **LICM — beyond top-level invariants** (§B.1). Scalar top-level
  `let x = <invariant>` hoisting, an invariant **sub-expression** spliced
  out of a larger still-variant term (a synthesised preheader temp via
  `LocalMinter`, staying inside the `trivial_leaf_children` family so no
  `Call` / `Field` / `Index` / `Match` boundary is ever crossed), and a
  `Call` to a function proven pure (`memory(none)`) + non-throwing all
  ship (`hir_passes/licm`); open: `ForIn`, and invariance through pointer
  stores (still gated behind the coarse `body_writes_memory` veto — no
  alias analysis).
- **Reduction recognition** (§B.15). Detect `sum`/`max`/`min`
  shaped accumulators so they can vectorise. Gain : +3–8% +
  vectorisation unlock.
- **Refcount inc/dec elision** (§C.1). Drop the pair when a local
  is provably unique-owned (no aliasing read). Gain : +2–5%.
- **Bounds-check elimination** (§D.2). The static / dynamic / const-mask
  tiers and the `hir_analyses::relational` engine (difference-bound domain +
  class-invariant + interprocedural `cap ≥ 1`) are documented in
  [`../docs/sema/analyses/relational.md`](../docs/sema/analyses/relational.md),
  together with §9 "Measured limits" — the sweeps that settle which next steps
  are *not* worth taking (the composition is not the gap; `loop_bounds_hoist` is
  gated by the call rather than the receiver type; an alias oracle does not pay
  for its risk against today's consumers; and the allocation relationships the
  HIR does not carry, with the reason each stays that way). Nothing open here.

#### 6.5 Codegen emission shape

Source (folded) : sprint-01 codegen emission audit.
Each refactor changes the IR shape codegen emits, with no surface
behaviour change.

- **Aggregate init via `insertvalue` chains** (A-1). Today
  tuple / struct / fixed-size array inits emit
  `alloca + memset + N stores`. When escape-analysis proves no
  address leak, lower to `insertvalue` chains (or const aggregate
  when fully literal) so LLVM keeps the aggregate in registers.
- **Unified function epilogue** (A-5). Replace the N `ret`
  blocks per function (one per exit path) with a single
  `epilogue` block all paths branch to. Reuses the now-unified
  `ctx/cleanup/unwind_chain` machinery on the clean side.
  Risk : the spawn thunk (`concurrency/thunk.rs:109`)
  **deliberately** bypasses the chain (see its top doc) ; any
  unified-epilogue implementation must preserve that escape
  hatch.
- **Skip `stamp_type_id` on never-downcast classes** (E-3).
  Add `has_dynamic_dispatch: bool` to `HirTypeDef::Class`, set by
  a sema scan ; codegen elides the type-id store at the alloc
  site when false. Saves 8 B per instance for value-only classes.
  Open, soundness-critical: the "never downcast" scan must also
  clear every class the exception machinery type-matches on
  (`catch (e : T)` reads the stored type-id), so the scan spans the
  exception-dispatch surface — do it with that owner, not in
  isolation. The read is at the object-init/alloc site, not an
  attribute.
- **A "≥ 1" range set feeding divisor-nonzero** (E-4, divisor
  half). **Landed.** `hir_analyses::positive_range` runs after
  `div_guard` + `range` (both in `requires`), reads the divisor's
  converged interval from `HirProgram::nonneg_values`, and — when it
  `is_positive()` (`lo >= 1`, so both `0` and `-1` are excluded, the
  two signed-`idiv` trap inputs) — adds the `Div`/`Mod` node to
  `div_guard_safe`. This is the sound recovery of the variable-divisor
  case `div_guard`'s doc names (the range engine confines the interval
  to the divisor's two's-complement range, so no wrap can slip a `0` /
  `-1` past the elided guard). Codegen is unchanged: `ops::arith`
  already reads `div_guard_safe`. Sample:
  `optimize/div_guard_positive_divisor.axle`. Coverage note: a divisor
  is only in `nonneg_values` when the range engine also proved the
  *dividend* non-negative at that site (its `mark_nonneg` couples the
  operands); a positive divisor with a possibly-negative dividend is a
  further, sound extension (mark the divisor independently in
  `range/eval.rs`).
- **Skip `malloc_array` count<=0 guard when provably positive**
  (E-4, malloc half — open). The guard codegen now emits is
  `count >= 0` (a `count == 0` empty allocation is valid), so the
  `≥ 0` `nonneg` fact already suffices; the gap is that
  `decide_malloc_array` only elides on a literal count
  (`count.as_int_literal()`), never on a `Local` the range analysis
  proved `>= 0`. Wiring the proven interval into `decide_malloc_array`
  (as `positive_range` now does for `div_guard_safe`) closes it. A
  real `-O0` win — LLVM does not const-fold the surviving branch at
  `-O0`.

#### 5.8 Scalar-optimisation transform follow-ups

The post-check scalar optimisers (`self_tail_call`, `licm`, `cse`,
peephole) landed conservatively; each leaves a documented "not wired"
edge worth a future increment. Docs:
[`transforms/tail-call-tre.md`](../docs/sema/transforms/tail-call-tre.md),
[`licm.md`](../docs/sema/transforms/licm.md),
[`cse.md`](../docs/sema/transforms/cse.md).

- **TRE** — handles only *direct* self-recursion with by-value scalar
  params. Open: mutual tail-recursion (needs an SCC over the call graph);
  non-tail self-calls left as recursion; non-scalar params (would need the
  per-iteration drop/refcount machinery to be re-runnable).
- **LICM** — hoists a whole top-level `let x = <invariant>` binding, an
  invariant subexpression buried inside a larger still-variant term
  (synthesised temp + in-place rewrite, via `LocalMinter`), and a call to
  a function proven pure (`memory(none)`) + non-throwing. Open: non-scalar
  invariants (gated on drop-order reasoning); invariance through pointer
  stores (needs alias analysis).
- **CSE** — intra-block only, pure non-trapping arithmetic. Open:
  inter-block CSE across a control-flow merge (needs liveness across block
  boundaries); div/mod candidates (gated on a trap-position analysis).
- **Peephole** — the `x % 1` / `c ? x : x` collapses are purity-gated to
  literal/local/param/`this` leaves. Open: extend the purity oracle to
  recognise more provably-pure subtrees (e.g. a call to a `purity`-stamped
  `nofree`/`readnone` function) so the collapse fires on them too.

These are throughput wins, not correctness gaps — each is sound by
omission today.

#### 15.9 Perf opportunities catalogue (sprint-02 PERF_AUDIT)

Source : sprint-02 perf audit (git history) — opportunities + LLVM
attributes missing + HIR optimisation passes, with a prioritised
plan ordering ~30 opportunities by gain / cost ; the top-line items already
land in §6.3 / §6.4 here, but the long tail (escape→TBAA,
loop-unroll heuristics, partial inlining, branch hinting from
profile data) deserves a dedicated tracking pass when -O0 perf
work resumes.

---

## D. Refactor & maintenance 🔧

*Dette technique iso-comportement. Aucun changement de surface observable.*

### 10. Maintenance refactors

#### 10.1 Oversize files (> 400 LoC) — split needed

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/io/io.axle`                 | 726 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Not caught by `check_file_lengths.sh` (it scans only `.rs`); soft/judgment item. |

(Most >400 files from the V1 audit have shipped their splits.
Track new oversize as they appear.)

#### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `simd.rs`, `slot.rs`,
  `spill.rs`, `array_storage.rs`, `termination.rs`, `exit.rs`
  under a `lowering_helpers/` sub-dir, or rattach to natural
  family.
- `axle_codegen/src/hir_codegen/optimization/` →
  `optimization/{annotations/, attrs/, metadata/}`.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

#### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (14 pub fields) into `ProgramCtx` +
  `FunctionCtx<'p>` + `ExprCtx<'f>`.
- Split `EmitState` (321 LoC, 6 caches) into `EmitStateLong` +
  `EmitStateScoped` with snapshot/restore.

#### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~64 access sites).

#### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

#### 10.6 DRY helpers (sprint-01 P3 items)

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes. Originally surfaced by
the sprint-01 DRY helpers audit (now folded here).

**Visitor / trait patterns**

- **`bottom_up_rewriter!` declarative macro** (B1). Five sema
  rewriters duplicate the `walk_hir_expr_mut` + `try_rewrite`
  pattern. One macro generates the visitor + recursion glue.
- **`ScopeGuard` RAII** (B2). `push_bounds_scope` /
  `push_null_scope` etc. all need matching pops. RAII guard
  catches the missing-pop class of bugs at compile time.
- **`walk_all_blocks` generic walker** (B3). Four analyses
  re-invent the nested-block walker. Expose one in
  `axle_hir::walker`.
- **`CurrentFnTrackingVisitor`** (B4). Three LSP visitors
  maintain a `current_fn: Option<FunctionId>` ad-hoc. Lift to a
  shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  through a common trait if a third slot kind (e.g. captured /
  phi-backed) is ever added.

**Large factory rollouts**

- **`SemanticError` factory rollout** (R2). ~200 inline
  `SemanticError { code, span, message, hint }` construction
  sites should route through named factories
  (`SemanticError::missing_main(span)`, etc.). Half migrated ;
  the remaining ~100 sites are mechanical.
- **`LowerFnCtx` RAII** (R5). The `enter_fn` / `leave_fn` pair
  is open-coded at 3 sites ; an RAII guard ensuring `leave_fn`
  fires on every path closes the leak class.
- **`impl_arraylist_for!` macro** (R6). Five concrete-dim
  stdlib collections reproduce the `push` / `pop` / `get` /
  `set` / `len` skeleton. A declarative macro replaces ~600
  lines of boilerplate across `stdlib/native/collections/`.

#### 10.7 Naming + visibility opportunistic cleanups

Dispatcher-handler `lower_<HirStmtKind>` sweep landed (`lower_while`,
`lower_do_while`, `lower_for_loop`, `lower_array_fill`,
`lower_array_copy`, `lower_super_call`). Two low-priority
residuals stay open as opportunistic pickup :

- **7 remaining `pub fn` in `hir_builder/` to tighten to
  `pub(crate)`** — 96 % of the surface is already tightened ;
  a caller-audit must confirm no external consumer before each
  flip. S4 priority.
- **Doc-comments cross-crate audit** — spot-check on
  `axle_common::abi` shows ~3 `pub` items without `///`. The
  original "~80 missing" count is stale ; a ligne-à-ligne sweep
  is needed to refresh. S3, sprint séparé.

---

#### 4.2 Migration `handles::with(...)` → `with_or_*`

The mechanical follow-up to the ReadWriteLock / CountDownLatch
migration in `8c713994`. **The old "~125 sites / 3 shapes" estimate was
wrong**: the tree carries ~46 remaining `handles::with(` call
expressions, and only one of the three proposed shapes is a
behaviour-preserving fit for its helper.

- ✅ **`handles::with::<T,R>(h, f).unwrap_or(LITERAL)` →
  `with_or_default::<T,R>(h, LITERAL, f)` — DONE (16 sites).**
  `with_or_default` *is* `with(...).unwrap_or(default)` (same no-lock
  deref, no new bound), so the substitution is provably identical.
  Migrated: `concurrent/atomics.rs` (incrementAndGet / decrementAndGet /
  addAndGet i64, AtomicBoolean get / compareAndSet),
  `concurrent/locks.rs` (tryWriteLock, Semaphore.tryAcquire),
  `net/http.rs` (HttpResponse.isSuccess), `text/regex.rs`
  (Pattern.matches, Matcher.groupCount / start / end),
  `system/process.rs` (waitFor / exitValue / isAlive / pid). Guarded by
  `handles::tests::with_or_default_matches_with_then_unwrap_or_on_live_handle`
  (+ `_returns_default_on_null_handle`).

Residual shapes that do **not** migrate cleanly (each would change
behaviour or has no helper — keep `with`):

- **`.unwrap_or_default()` (12 sites, all `R = String`)** — expressible
  as `with_or_default(h, String::new(), f)`, but the extra positional
  forces rustfmt into a vertical multi-arg block that is *longer and
  uglier* than the 2-line `.unwrap_or_default()` original; §4.2 targets
  the `.unwrap_or(LITERAL)` shape, not this. Left as-is (cosmetic-only,
  no net gain). Sites in `net/http.rs`, `net/inet.rs`, `text/regex.rs`,
  `system/process.rs`.
- **`with_or_raise` — NOT a fit for the 2 socket-close sites.** The
  `net/socket.rs` close shape is `let res = with(..); release(..); if
  let Some(Err(e)) = res { raise }` — the **null path is silent** and a
  `release` runs between. `with_or_raise` raises on *both* `None` and
  `Err` and never releases, so migrating would newly raise on a null
  handle (behaviour change).
- **`with_some_or_raise` — NOT a fit for the 2 nested-Option sites.**
  `system/process.rs:ProcessBuilder.start` and
  `net/async_io.rs:acceptAsync` both collapse the inner `None`
  (poisoned lock / not-listening) into the *same* class as the null
  handle (`IOException`), whereas `with_some_or_raise` raises
  `NoSuchElementException` on `Some(None)` — different exception class.
- **`.unwrap_or_else` / `.flatten()` / `let _ =` discard / bare-stmt /
  single-level `let … else` raise / nested `with`** — no matching
  helper (`with_or_else` does not exist), or the closure returns `()`
  and the call is a fire-and-forget statement. All correct on `with`.

**The migration is behaviour-preserving DRY, NOT a concurrency fix.**
`with_or_default` takes no lock — it is literally `with(...).unwrap_or(default)`,
an unsynchronised `*const T` deref. The "closure read while another thread
`release`s the handle" hazard is inherent to the raw-pointer-handle design
(a handle is a bare `Box<T>` address widened to `i64`, per
`native/handles.rs`), and no `with_or_*` variant addresses it. Closing it
needs a real lifetime/liveness guard on the handle itself (deterministic
scope-end `close()` emission is the planned structural guard, per the
`handles.rs` safety model doc) — out of scope for this mechanical pass.
Not blocking.

#### 6.6 Other open codegen items

- ✅ **`string_concat` O(N²) — CLOSED.** A flat `StringConcat` of ≥
  `limits::STRING_CONCAT_VARIADIC_MIN_PARTS` (= 3) parts — the wide-interpolation
  shape `"[${a}|${b}|${c}]"` — lowers to a single variadic
  `axle_string_concat_n(parts, count)` (`abi::symbol::STRING_CONCAT_N`,
  `expr/strings.rs::concat_variadic`): one allocation, each part copied once
  (O(N)), replacing the left-folded chain of N−1 binary `__string_concat` calls
  and their O(N²) prefix recopy. The `runtime_attrs` catalog now stamps the same
  producer attributes on `axle_string_concat_n` as on its binary sibling
  `__stringConcat` (return `noalias` / `nofree` / `willreturn` / `nounwind`), so
  the more-expensive variadic path is no longer pessimised harder than a 2-part
  `a + b` (it was earning *no* attributes, not even `nounwind`). Guards:
  `runtime_attrs::tests::variadic_concat_matches_binary_concat_producer_shape`
  (row parity) + `expr::strings::tests::wide_string_concat_declaration_carries_return_noalias`
  (the return `noalias` on the emitted declaration, fails without the row) +
  sample `compile_pass/optimize/wide_interp_concat_producer_attrs.axle`.
  Residual (open, larger): a sema-side flattening of a left-folded `a + b + c`
  binary `+`-chain into one flat `StringConcat` so the O(N) variadic path fires
  for chained `+` too, not only for interpolation — `materialize_temps` splits
  the chain into nested 2-part concats today.
- `inkwell::types::BasicTypeEnum::ScalableVectorType` match arms
  — silent dependency on ARM SVE LLVM types. Wait for inkwell to
  gate behind a feature, or add an
  `unimplemented_unreachable_branch!` macro.
- 32-bit hosts unsupported. The `u64` cache keys mitigate the
  immediate issue; full 32-bit support needs a target sweep.
- Spawn ctor thunk (`concurrency/thunk.rs::emit_ctor_alloc_call`)
  still hand-rolls the `malloc + zero-init + ctor call` sequence
  that `alloc/heap.rs::lower_alloc` owns for the non-spawn `new T()`
  path. The RTTI-tag stamp is already shared (`cg.stamp_tag`) and the
  `malloc` goes through `cg.emit_struct_malloc`, but the zero-init /
  ctor-call steps are duplicated. Full unification is
  gated on decoupling `lower_alloc`'s pipeline from its HIR-arg
  source (the thunk already holds unpacked LLVM values, not HIR).

#### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `malloc_array` (`mem/malloc_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`tables.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.

---

#### 15.7 LSP handler taxonomy (optional)

`completion.rs` has been split into a `completion/` submodule and
`server.rs` is back within the 450-line cap (434 LoC), so the file-size
pressure is gone. The remaining (optional) step is foldering each
dispatcher handler into `handlers/{hover, completion, goto_def,
code_action, …}.rs` with a stable internal contract, so the future
Salsa layer (§7) can plug in per-handler. Low priority — no convention
violation outstanding.

Re-assessed (v0.6.6 LSP pass): still deliberately deferred. The reorg
would touch every one of the crate's ~37 top-level modules (`lib.rs`'s
`pub mod` list plus every `crate::hover::` / `crate::completion::` / …
call site) for a directory rename with no behavioural payoff — no
`tools/check_*.sh` flags the current flat layout, and CONV-017 (≤450
production lines) is already satisfied everywhere. Blind, uncompilable
churn across that many files is a worse trade than leaving it queued
for whoever actually wires the Salsa per-handler plug-in point (§7) —
that work will touch the same files anyway and is the natural moment to
fold them.

#### 15.8 Sema↔codegen contract P0 violations

Source : sprint-02 hir_builder ↔ codegen audit (git history).
Multiple weeks across several PRs.

Mostly resolved — §6.2's reconciliation closed the genuine residuals
(nonnull on params / field loads / local loads, call effects /
tail-position, auto-vectorize hints all sema-stamped; branch weights
and per-callee facts ruled N/A). Path-aware struct-field TBAA and
per-load `!align` have since landed (`tbaa/`, `align_md.rs`); the only
survivor of this chantier is scoped `!alias.scope`/`!noalias` (§6.3, A-2),
which needs an intra-fn aliasing analysis before it can stamp an
`AliasScope` on the access nodes.

A codegen-wide re-sweep of the contract (CONV-001…004) confirms
`axle_codegen` is free of HIR-shape fact re-derivation: no
`fn(&HirExpr | &HirStmt | &HirBlock) -> bool/Option/int/String`
predicate exists, and every consumed fact (index/range signedness,
bounds policy, tail-position, slot class, refcount atomicity,
`static_buf_count`, zero-init, may-throw, return-unit-ness) reads a
sema-stamped field. Two contract follow-ups remain, each blocked on a
stamp sema does not yet emit — both cross-crate, not codegen-local:

- **`Borrows` refcount skip** (`alloc/refcount/mod.rs`
  `refcount_inc`/`refcount_dec`): the "skip the net-zero count bump"
  decision reads the sema-stamped `param_is_borrows`, but keys it on
  `if let HirExprKind::Param(pid) = &inner.kind` — an emission-shape
  choice gated on the operand's `.kind`. Contract-pure fix: stamp the
  net-zero skip on the `RefcountInc`/`RefcountDec` HIR node (axle_hir +
  sema `refcount_balance`) so codegen reads a bool and drops the `.kind`
  unpack. Note this `if let` form is invisible to
  `check_no_kind_match_outside_dispatcher.sh`, whose pattern matches
  only `match &x.kind` / `matches!(&x.kind`, never
  `if let … = &x.kind` — a mechanical-enforcement gap: a future
  fact-deriving `if let … = &e.kind` would evade the gate. Hardening the
  gate to the `if let` form (with fixtures, per §"a gate is tested or it
  is decoration") + whitelisting this legit variant-unpacker is the
  tooling-side companion.
- **RTTI class-descendant closure**: `x is Class` computes the accept
  set in codegen (`expr/rtti.rs::collect_descendants` / `reaches`,
  walking `cg.indices.class_bases`), while the sibling `x is Trait` path
  reads sema's stamped `trait_impl_closure`. Asymmetric — the
  class-descendant closure could be sema-stamped for parity. Low
  priority: it traverses a resolved inheritance index, not HIR expr
  shape.

## E. Tooling & infrastructure 🛠️

*Outillage compilateur, LSP, CLI, tests d'infrastructure, benchmarks.*

### 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl). See
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

**v0.6.6 surface (`await all` / `Async::all`, array spread/concat)
verified.** `hover::kinds::describe_kind` and the HIR walkers
(`walk_hir_expr{,_mut}`, `SpanIndex`'s collector) already handle
`JoinCreate` / `ArrayConcat` exhaustively — no missing hover or
semantic-token-descent case; the semantic-token colourer's own
`ArrayConcat`/`JoinCreate` wildcard is intentional (no identifier span
of their own to paint beyond what recursion into their children already
colours). Added `completion/snippets.rs` entries (`awaitall`, `spread`)
and three `hover.rs` tests locking in the exact coverage — two green
(`Async::all(...)` stored and `await Async::all(...)` both resolve
`JoinCreate` correctly) and one pinning a real, verified gap: `await all
futures` (the sugar spelling) can never resolve to `JoinCreate` because
sema stamps it with the exact same span as its wrapping `Await`. Not
fixable inside `axle_lsp`; tracked with the root cause in
[`lsp-roadmap.md`](lsp-roadmap.md) §"P1 — Navigation completeness" for
`@architect`/`@dev`.

#### 7.1 Editor distributions

Client-side editor packagings, distinct from the server-side LSP work
(see [`lsp-roadmap.md`](lsp-roadmap.md)).

- **VSCode extension** — `editors/vscode/` with `package.json`,
  TextMate grammar (`syntaxes/axle.tmLanguage.json`), and a thin
  `extension.ts` that spawns the `axle-lsp` binary via
  `vscode-languageclient`. Marketplace publishing once
  syntax-coherence sweep (§15.5) stabilises the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

### 9. CLI / tooling

> Scoping note: the flags below (`--sanitize`, `-g` DWARF, `--no-strip`,
> the valgrind memcheck hook, the musl lib-list) all bottom out in
> **`axle_codegen`** — the linker invocation (`binary/linker.rs`
> `configure_unix_linker`) and the instrumentation / debug-info emitters —
> not in `axle_cli`. They are CLI-*surfaced* but codegen-*owned*, so a
> pure-CLI pass cannot land them without a matching codegen change (add
> the flag to `PipelineOptions`, thread it through `make_compiler`, and
> implement the behaviour in the codegen linker/emitter). Tracked here as
> the driver-side entry points; the mechanism is a codegen item.
>
> ✅ **`axle build --incremental` shipped** (opt-in whole-artefact cache,
> `axle_cli::build_cache`) — see §15.2 for the full contract and the
> remaining incremental-build work.

#### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`. (codegen: pass
      `-fsanitize` instrumentation + link the sanitizer runtime.)

#### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`). (codegen emitter.)
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
      (codegen: the strip decision is in `binary/linker.rs`, not the CLI.)
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

#### Tests stress (fixtures missing)

- `binary_emit/` end-to-end (compile + run + exit code check)
- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

#### Link-target coverage

- **musl / non-glibc Unix unsupported** — `configure_unix_linker`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

#### Workflow

- The cross-pass invariants suite (23 tests) in
  `crates/2-sema/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

#### Compiler observability + profiling tooling

Source : `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

- **`tracing` migration.** Replace ad-hoc `eprintln!` in compiler
  internals with `tracing` macros + `RUST_LOG`-filtered subscriber,
  so users can selectively enable per-pass / per-crate diagnostic
  output without recompiling.
- **DWARF emission (real impl).** `-g` / `--debug-info` ships as a
  CLI flag but the underlying `DebugInfoBuilder` calls are stubs —
  source-line tables aren't emitted, types aren't described, no
  variable scope info. Needed for gdb / lldb / `perf` symbolisation
  to be useful at all.
- **Hardware-counter collection wrapper.** §10 of the guide
  documents how to read `perf stat` (cache misses, branch
  mispredicts, TLB faults) but provides no tooling to auto-collect
  and correlate with the existing flamegraph harness. A `cargo
  run -p axle_bench -- profile` wrapper is the natural home.

---

### 16. Testing infrastructure

Surfaced by the sprint-01 test-coverage review (folded here; the
snapshot doc is retired).
Beyond the resumption checklist in §12, three coverage gaps need
dedicated infrastructure :

#### 16.1 Concurrency / race fixtures

Zero fixtures today exercising the runtime under multi-thread
load. Need : refcount drop race (1k threads dec'ing the same
ptr), mutex contention (100 threads on one key), spawn-join race
(10k spawn+join cycles), arena re-entrance guard
(`C-01`/`H-04`). Likely under `tests/stress/concurrency/` with
manual `cargo test --release -p axle_runtime`.

#### 16.2 Property-based tests (proptest)

Targets : AST↔HIR roundtrip stable, HIR→LLVM-IR emission
deterministic, `const_fold` idempotent, `escape::collector`
monotone in marking, type-inference deterministic across permuted
input order. ~5–7 days of infrastructure + first targets.

#### 16.3 Snapshot tests (insta) for LSP / diag / IR

Today no insta tests. Add for : LSP responses (hover / completion
output), diagnostic ariadne output (one snapshot per E-code), IR
dumps for critical samples (`try_catch_basic.axle` and friends).
Tripwire for refactors that silently change user-visible output.

#### 16.4 Fuzz harness integration

See §15.3 — fuzz/ is its own workspace but the regression promotion
path lands tests in this main workspace's `tests/regression/`.
Once fuzz lands, this section becomes the home for cross-referencing.

The first stable-toolchain bridges are in place: `axle_cli` integration
`hir_well_formed` (I-SEMA-3/5 oracle over `compile_pass` + committed
`fuzz_sema` regression seeds, with planted-violation non-vacuity proofs)
and `stdlib_meta_roundtrip` (bincode roundtrip on the real embedded
metadata). Both run under a plain `cargo test --workspace`, so a
fuzz-class regression no longer waits for a scheduled nightly run.

#### 16.5 Watchdog fixture coverage

`tools/watchdogs/test_watchdogs.sh` is what separates "this gate found
nothing" from "this gate looks for nothing" — it runs a covered gate against
a fixture it must reject and one it must accept. **Most gates are not
covered.** The uncovered ones are green in CI on the strength of their
pattern never having been shown to fire. The harness prints the ratio it
achieves on every run, so the size of the gap is read off the run rather
than off a number written here, which would rot.

The cost of that is measured, not hypothetical. `check_no_burst_builder.sh`
reported OK over 68 raw `cg.mcg.builder` calls because it grepped a dotted
chain on one line and rustfmt splits it across three.
`check_hir_read_is_confined.sh` met the same trap on `cg.hir`: a single-line
grep saw 4 accesses where 14 were live, and one of the ten it missed
(`cg.hir` ending a line, the chain continuing below) was invisible to *two*
hand-written greps before the fixture forced the third pattern out.

The rule for closing the gap: a gate earns a fixture pair when it is next
touched, and the `bad` fixture must plant the shape the gate did **not**
previously see — a fixture that only replays what the pattern already caught
proves nothing. Write the pattern against the *rustfmt-formatted* shape of
what it forbids.

Priority order for the remaining gates, by what a blind spot costs:
`check_no_unwrap.sh` / `check_no_panic_family.sh` (a surviving panic crosses
the FFI edge), `check_no_kind_match_outside_dispatcher.sh` and
`check_no_hir_walker_in_codegen.sh` (CONV-001 drift — the miscompile class),
`check_no_inline_threshold.sh` (SSOT drift), then the rest.

#### 16.6 Residue of the responsibility campaign

The eight lots of `.claude/audit/responsability/` are delivered. What follows
is what those lots did **not** cover, verified by reading the tree rather than
by trusting the reports. It lives here because a dated report is a snapshot
and this file is the ledger; the reports keep the full argument for each item.

**The five unpiloted engines are settled** — motif ⑤, the campaign's central
one. `ElemGep`, `Diamond` and `StructuredCfg` were adopted (the last through
`BuiltCfg`, which both CFG consumers now build). The other three were decided
rather than left pending, two of them by deletion:

- `KeyIntern` — **adopted**. `relational::terms::KeyMap` had hand-rolled the
  same table over a bare `HashMap<Term, u32>`, and answered its six by-shape
  queries in hash order. One of them, `field_terms`, sorted by key with the
  comment "so inference is reproducible" — so the order *is* observable, and
  determinism was a thing one query remembered rather than a property of the
  table. `KeyMap` now wraps the kernel table and answers through `keys_where`,
  which enumerates in mint order by construction.
- `ExprFamily` — **deleted**. Its premise is that a pass reasons by family and
  routes through the taxonomy instead of enumerating variants. Every candidate
  consumer here is a correctness walk (escape, drop insertion, ownership), and
  each enumerates variants *precisely so a new one breaks the build* — see the
  comment in `escape/collector/walk.rs`. Routing those by family would let a
  new `HirExprKind` join a no-op group silently, which is the failure the
  enumeration exists to prevent. A taxonomy whose adoption would weaken the
  guarantee its callers depend on has no sound consumer, and it had no consumer
  in fact. The `project.rs` views (`PlaceRef`, `ControlFlowRef`, …) are a
  different mechanism, are adopted, and stay.
- `solve_interprocedural` — **deleted**. It is the *least*-fixpoint summary
  driver, and its own doc says it "cannot bootstrap a fact that is mutually
  inductive with no unconditional base case". The only consumer this compiler
  has — the whole-program relational fixpoint — is exactly that case (a loop
  invariant and an entry precondition, each provable only under the other), so
  it drives the kernel's greatest-fixpoint driver `assume_verify_loop_invariants`
  instead. Two answers to a question with one.

**The spelling-derived facts in the builder are closed** (motif ④), with one
correction to the audit. `main_present.rs` and `interproc_fault` now ask
`is_program_entry()`; `method.rs` reads privacy through `naming::is_internal`.
But `static_call.rs`'s `name == "Shared"` is **not** an instance of the motif:
at that point sema is resolving an identifier the user typed, not deriving a
fact from a symbol a previous pass minted. There is nothing earlier to stamp.
The real defect there was SSOT — `naming::SHARED_TYPE_NAME` and
`WEAK_TYPE_NAME` already existed and the site respelled them — and it is fixed
by naming, not by stamping. `__lambda_` appears only in a test helper.

**The seven `HirNodeId`-keyed side tables are still double-written.**
`div_guard_safe`, `loop_invariant_divisors`, `nonneg_values`,
`assume_suppressed`, `inlined_ctor_sites`, `discharged_faults`,
`call_site_unwind_cleanups` all still live on `HirProgram` beside the field
each fact now also occupies on its node. Their remaining readers are
sema-internal, which is why they were kept; retiring them is a reader
migration. The hazard is written into `hir_codegen/read/program.rs`: a keyed
entry does not follow a cloned subtree, and `inline_trivial` / generic
instantiation renumber what they copy.

**Open findings from `sema-lowering-hir-builder-drift` that no lot claimed.**
That report's P0s were listed as "reported, not re-verified" in the synthesis
and never entered the battle order. Confirmed still open by reading:
`HirPattern::Unsupported(String)` (sema knows why the pattern is unsupported
and forgets it into a string), the `unwrap_or(HirType::Unit)` recovery chain in
`expr/assignment/mod.rs`, and a `struct` literal that may omit a pointer field
with no diagnostic. The rest of that report is unverified either way.

---

#### 15.2 Incremental build / function-level cache

Source : `.claude/audit/sprint-05/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week.

Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions.
Architecture target : §2 of the audit (Salsa-style queries,
content-hash inputs, per-FunctionId memoization). Phase 0 design
is done on paper. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

✅ **First slice landed (coarse, whole-artefact).** `axle build
--incremental` (opt-in, off by default) skips codegen + link when a
content-addressed key is unchanged since the last successful build.
`axle_cli::build_cache` computes the key from the fully-resolved source
+ every codegen-affecting option (opt level, target triple / cpu /
features, PIE, link libs + paths) + the embedded-stdlib fingerprint
(`STDLIB_SOURCE_FINGERPRINT`) + the compiler exe's own mtime (so any
relinked `axle` invalidates the cache). Stamp lives under
`.axle-cache/<artefact>.stamp` beside the output. Correctness contract:
a miss / missing stamp / missing artefact / any read failure always
rebuilds — it can only ever cause an unnecessary rebuild, never a stale
artefact. Unit-tested key derivation (source / opt / emit / target /
list-framing sensitivity) + a record→hit→miss roundtrip. Wired on the
single-file and single-crate project paths; `run` deliberately never
caches.

**Reste (le vrai chantier §15.2)** :
- **Multi-crate caching** — `build_project_command`'s ≥2-crate branch is
  not wired; its key needs every crate's merged source folded in (and
  ideally per-crate, so editing one crate rebuilds only it).
- **Skip parse/sema too** — the first slice still runs `resolve()`
  (lex+parse of every module) before the key check; only codegen+link
  are skipped. A pre-resolve input-fingerprint (raw file bytes + import
  graph) would skip the front-end as well.
- **Per-`FunctionId` memoization** — the real Salsa-style target: a
  body-only edit recompiles one function, not the whole unit. Needs the
  query/fingerprint layer from the audit's §2, unbuilt.
- **Cache eviction / GC** — `.axle-cache/` grows one stamp per distinct
  output name; no pruning of stale stamps yet (cheap — a few bytes each —
  but unbounded over a project's lifetime).

#### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/sprint-03/FUZZING_18_05_2026.md` (trimmed to the
residue — the base infra shipped). The `crates/axle_fuzz` workspace
exists (excluded from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`), the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed. Remaining, genuinely unbuilt:

- **Structured/type-directed generators** (`arbitrary`-based `ast_gen` /
  `hir_gen` / `ty_gen`) — the audit's largest deliverable; the shipped
  harnesses drive raw bytes through the real pipeline instead. (Also
  tracked in §0.2.)
- **`fuzz_roundtrip_source`** — O0-vs-O3 self-differential miscompile
  harness.
- **Triage tooling** (`triage.sh`, `classify.sh`, `update_regression.sh`)
  + auto-promotion of minimised crashes to `tests/regression/`. *Partial:* the
  committed regression home now exists — `crates/axle_fuzz/regression/<target>/`
  (version-controlled, unlike the gitignored `corpus/`), re-seeded into the live
  corpus by `seed_corpus.sh` on every run and replayed on the stable toolchain
  (see the mirrors below). `regression/README.md` documents the
  `tmin` → commit → re-seed promotion flow. The two live crashes
  (`fuzz_sema` I-SEMA-5 dup, `fuzz_hir_meta_roundtrip` unstable roundtrip) have
  reserved slots + drop instructions but **no committed seed yet**: minting one
  requires a fuzz run to reproduce and minimise (an unverified seed is
  decoration — repo doctrine). The auto-`classify.sh` scripts are still unbuilt.
- **Stable-toolchain oracle mirrors (new).** The fuzz oracle only runs under
  nightly; two `axle_cli` integration mirrors now enforce the same contracts on
  every `cargo test --workspace`:
  - `hir_well_formed` — runs the I-SEMA-3 / I-SEMA-5 checks over the whole
    `compile_pass` corpus **and** any committed `regression/fuzz_sema/*.axle`;
    non-vacuity proved by two planted-violation tests (`oracle_flags_*`) that
    corrupt a real analysed HIR and assert the checker fires.
  - `stdlib_meta_roundtrip` — pins bincode roundtrip stability on the real
    embedded `STDLIB_METADATA` / `RUNTIME_METADATA` blobs (the production
    mirror of `fuzz_hir_meta_roundtrip`).
- **Fuller oracle coverage** — only I-SEMA-3/5 and I-CG-3 are enforced
  today; the rest of the §5 invariant catalogue is aspirational.

### 18. Multi-language benchmark infrastructure

Phase C (the benchmark runner) is shipped in-tree as `crates/6-tools/axle_bench/`
(`axle bench --compare cpp,rust`, `axle profile`), and a multi-language
corpus already lives under `tests/bench/` (`mandelbrot`, `nucleotides`,
`arena_micro`, `simd_sort`, …) — `http_server` is a separate, dedicated
cross-language harness under `tests/http_server/` (its own driver +
runners), not part of this per-language-adapter corpus. The standalone
phased plan
was retired: Phases A and D–G assumed a 3-repo **GitLab** topology
(`axle-dev` / `axle-benchmarks` / `axle-website`) that was not adopted —
this repo ships the runner in-tree and uses GitHub Actions. The only live
backlog is **Phase B's named comparable suite** (`matmul_128`,
`primes_sieve`, `string_concat`, `fibonacci_recursive`, `nbody` + the
`ownership_chain` / `exception_polling` / `arena_alloc` micros), which do
not yet exist under those names. The greenfield sister-repo / website
phases below are kept only as the original sketch — treat the GitLab/CI
specifics as obsolete.

Each Phase-B entry is a three-language triple (`<name>.axle` + `.rs` +
`.cpp` under `tests/bench/<category>/<name>/`) plus a `manifest.json`
blurb, and is only landable once all three compile and agree on output —
so it belongs to a session that can build and run, not a no-build infra
pass. Do not commit a bench triple that has not been compiled and shown to
produce identical results across languages (a broken bench is worse than a
missing one: the runner reports it as a language-speed reading).

#### 18.1 Phase A — `axle-benchmarks` repository init

New sister repo next to `axle-dev`. Directory layout
(`benchmarks/<name>/<lang>/`), `bench.toml` per-benchmark
convention (timeout, iterations, compile flags per language),
shared `tools/run.sh` orchestrator, `docs/adding-a-benchmark.md`
contributor guide, LICENSE.

#### 18.2 Phase B — Initial benchmark suite

Ten benchmarks split across the comparable / Axle-only / flame
buckets :

- **Multi-language (5)** : `matmul_128`, `primes_sieve`,
  `string_concat`, `fibonacci_recursive`, `nbody`. Axle / Rust /
  Go / C / Zig / TypeScript-bun implementations.
- **Axle-only (3)** : `ownership_chain` (move semantics
  micro-bench), `exception_polling` (try/catch overhead),
  `arena_alloc` (arena vs heap throughput).
- **Flamegraph targets (2)** : selected from above for
  per-release SVG generation.

#### 18.3 Phase D / E — CI pipeline

- `axle-benchmarks/.gitlab-ci.yml` (or GH Actions equivalent) with
  a **quick** mode (10 runs/lang, ≤ 10 min) on every push to
  trigger the multi-project pipeline, and a **deep** mode (50
  runs + perf-event capture + flamegraph SVG) gated to weekly /
  nightly.
- `axle-dev` ships a `publish_binary` job that pushes the
  newly-built `axle` binary to the bench repo before the deep
  run kicks off, so benchmarks track main without manual sync.

#### 18.4 Phase F — `/performance` dashboard

axle-website route consuming the latest bench output :

- Grouped bar charts (compile time / exec time / binary size)
  per benchmark × language.
- uPlot or Chart.js for client-side rendering.
- Lazy-load SVG flamegraphs (don't bundle MB of SVG into the
  initial page).
- Methodology section + hardware metadata header so numbers stay
  interpretable across hardware refreshes.

#### 18.5 Phase G — Long-tail

- Ratchet : `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses > N% vs the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

---

## F. Documentation 📚

*Dette documentaire interne restante.*

### 17. Documentation debt

The sprint-02 STALE list is cleared (full `.claude/docs` ↔ code sync,
every area). Open items:

- **Dual `ErrorCode` enums** :
  `axle_diagnostics::code::ErrorCode` (family-numbered E0101…, W0101…
  + `legacy_name`, W-codes never emitted) coexists with
  `axle_sema::error::code::ErrorCode` (the E0xxx scheme the catalogue
  documents). Worth a consolidation decision.
- `language.md` documents the shipped hybrid error model (the "Hybrid error
  model" bullet — `! E` return sets, `?` propagation, inline `catch`, E0005 non-
  silence) and the E-code catalogue covers the diagnostics. The pending doc work
  is a dedicated `expr!`-capture-into-`Result` subsection, gated on §15.1.
- `simd/auto-vectorize.md` defers its not-covered list here — keep it
  in sync with `hir_passes::auto_vectorize` when the pass grows.

---

## G. Reference 📌

*Pas du travail à faire : contexte, conventions, invariants, checklists, références rapides.*

### 1. Context & ground rules

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. Architecture and layering rules (R-01…R-09)
live in `.claude/docs/overview/pipeline.md` +
`.claude/docs/overview/crate-layout.md`.

Hard contracts that must not regress:

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **Errors sorted deterministically.** `analyze_with_opts` returns
  errors sorted by `(span.start, code)`.
- **cross-pass invariants suite (23 tests) passes** —
  `crates/2-sema/axle_sema/tests/invariants.rs`.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/5-stdlib/axle_stdlib/axle/*.axle`
+ `crates/4-runtime/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

#### 11.1 Conventions consolidées (rappel)

- Pas de factory `xxxNew` — `new IntList()` direct via le ctor
  synthétique routé vers `__axle_stdlib_<mod>_<Class>_new`.
- Dispatch static-style : `Class.method(args)` desugared en
  `(new Class()).method(args)` par sema.
- Handle classes : un champ `handle : i64`. Pas de champ d'état
  autre que le handle.
- Exception classes : zero field, zero method (placeholder).
- Throwing ABI : `(args..., err : *mut AxleException) -> T` avec
  return direct. `err` conservé pour compat ABI mais ignoré
  côté callee. `-> bool` sur natif throws-void = inversé
  (`true` = exception raised, `false` = clean).
- Naming : `handle`, `max` (pas `maximum`), `removeAt(i)` sur
  lists, `remove(arg)` sur sets/maps, `from(s)` pour les
  factories string (`of` reserved).
- Sema enforcement : `throw X(...)` requires `X` descendant
  de `Exception`. In user code every thrown / propagated exception —
  checked *or* unchecked — must be declared in the enclosing `! E`
  return set or caught (E0005, total non-silence); stdlib code is
  lenient. The `throws` keyword was retired — the error set lives in
  the return type (`: R ! E1, E2`).

#### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | `Process.argv()` inclut-il `argv[0]` ? | Garder les deux : `args()` (Java, sans binary name) + `argv()` (TS/Node, avec). Formaliser quand les arrays côté stdlib seront wired. |
| 2 | Optional vs `T?` ? | Coexistence. `T?` favori pour signatures ; `Optional<T>` pour pipelines fonctionnels une fois les lambdas dispo. |
| 3 | `Result<T, E>` ? | Pas urgent. Le set d'erreurs `! E` couvre la majorité. |
| 4 | Boxing wrappers ? | Attendre overload resolution FFI. |
| 5 | `BigInteger` / `BigDecimal` ? | Hors scope tant que primitifs 64-bit suffisent. Dépendance `num` côté FFI si demandé. |

#### 11.4 Known gaps (cosmetic / dependent)

- Ctor-throw with `extends Exception` skips the user ctor body.
  Gated on heap-alloc + cross-module inheritance lowering.
- `std/collections` exception placeholders shadow `std/lang`
  versions (stdlib build sees its own copies). Cosmetic — drops
  when cross-module sema is available at build time.

---

### 12. Resumption checklist

- [ ] `cargo test --workspace` green. Baseline: ≈1174 tests
      across the suites including the 23 cross-pass invariants in
      `crates/2-sema/axle_sema/tests/invariants.rs` and 1 visitor
      post-order regression in `crates/0-base/axle_hir/src/visitor/`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.

---

### 13. Invariants to preserve

- **HIR is the only codegen path.**
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTINS` (one declarative `BuiltinSpec` per builtin — name, arity,
  return type, memory/ownership effect) is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/2-sema/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are no longer reserved keywords.
- **Errors sorted deterministically.**
- **The cross-pass invariants suite passes.**

---

### 14. Tripwires

For any pass touching HIR / stdlib / runtime :

0. **Deux binaires périmés mentent silencieusement sur ton changement.**
   - Le serveur MCP lance `target/release/axle-mcp.exe` et linke le
     compilateur *in-process*. `cargo build -p axle_mcp` construit le
     **debug** et affiche « Finished » : le serveur continue de répondre
     avec l'ancien compilateur, sans le moindre avertissement. Rebuild
     `--release`, `axle_restart`, reconnecter. Le rebuild échoue en
     `os error 5` tant que le process tient l'exe → sortir le serveur
     d'abord. Signe : l'IR émis contient un symbole que l'arbre a
     supprimé.
   - `target/debug/deps/axle_runtime.lib` est cherché **avant**
     `target/debug/` (le binaire de test vit dans `deps/`). Une copie
     orpheline y fait linker `cargo test -p axle_cli --test integration`
     contre un runtime périmé, et `cargo build -p axle_runtime` ne la
     rafraîchit pas. La supprimer.

   Recoupe toujours avec `cargo run -p axle_cli -- build f.axle
   --emit={hir,llvm}`, qui utilise le code fraîchement compilé.

1. **HIR sérialisable inchangé pour `stdlib_meta.bin`** — nouveaux
   champs doivent être `#[serde(default)]` quand le type dérive
   Serialize/Deserialize.
2. **`#[axle_native]` proc-macro** ne touche pas aux types/return ;
   les helpers `with_or_*` doivent rester *appelables* depuis du
   code annoté `#[no_mangle] pub extern "C"`.
3. **`MethodId.0` indexe directement `HirTypeDef::Class.methods`**
   — tout split du dispatch table doit préserver l'ordre.
4. **`escape::promote_stack_allocations` rewrite `HirExprKind`** —
   si on enrichit `HirExpr`, le promoter doit copier les champs
   metadata.
5. **`HirVisitMut` est exhaustif** — ajouter un champ à une
   variante casse les walkers ; c'est le bon comportement, mais
   il faut accepter que la phase mette N walkers à jour.
6. **Tests de codegen synthétisent souvent des `HirFunction` sans
   passer par sema** — les helpers d'analyse doivent rester
   *pure-fn-callable*.
7. **`build.rs` du stdlib panique sur la moindre divergence FFI**
   — la migration des shims ne peut pas casser le mangling.
8. **Pas de `panic!` / `unwrap` hors tests** (CLAUDE.md) — tout
   helper introduit retourne `Result` ou `Option`.
9. **Decision log — `spawn` argument shapes.** `spawn fn(args)`
   (free function) et `spawn obj.method(args)` (method receiver
   captured in the thunk) sont les shapes supportées.
   `spawn builtin(args)` contre un builtin Axle comme `println`
   est **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

**Patterns to keep watching across future audits**

10. **`.expect()` in prod code** — every new `.expect()` outside
    `#[cfg(test)]` is a tripwire #8 violator. Watchdog grep is
    the long-term fix.
11. **Silent `_ => { ... }` fallback in HIR visitors** — escape
    collector, termination walker, ownership walker all used to
    leak this shape. New visitors must be exhaustive ; let the
    compiler flag missing arms.
12. **Return code ignored on `RuntimeCall`** — `refcount_dec`
    was the original offender (closed in G-02). Audit any new
    runtime shim with a non-void return.
13. **Documentation lying about Drop / free** — `AxleString`'s
    doc claimed it freed via `Drop` for years before G-01
    wired the actual scope-exit emission. Cross-check every
    ownership doc against `git grep`.
14. **Thread-local zeroed placeholders** — C-04's exception
    payload was the source. Any new thread-local `UnsafeCell`
    placeholder deserves a payload-class-specific check.

---

### 0.2 — Reliquat de session (ordre de reprise)

(P3c — retraits `auto` / `unset` / `~`-wildcard / `for-in` — et P3e —
compound assigns `??=` / `&&=` / `||=`, clôt PROP-048 — sont landés.)

- **PROP-012 (warning `volatile`)** est bloqué : sema n'a pas de canal
  warning — décision de design préalable. (Les autres items P3d —
  rejet `string + null`, rendu `string` minuscule dans les messages —
  sont landés ; vérifiés par les samples / probes. L'item `abstract class`
  d'origine a depuis été retiré avec le mot-clé `abstract`.)
- **P4 — incremental build** : rien de commencé. Stage 0 = scaffold
  `crates/axle_db` (Query/Db/MemoryCache + détection de cycles), puis
  blockers S (B-04/B-07/B-08/B-11), puis Stage 1 (TokenizeQ/
  ParseModuleQ derrière `AXLE_DB_DISABLED=1`). Plan : §15.2 +
  l'audit INCREMENTAL_BUILD_18_05_2026.md.
- **Review finale du diff `main..dev`** (demandée) : repasse
  anti-conneries restante. La partie sync `.claude/docs`
  (CONV-035/036) est faite, et la chasse aux commentaires en prose
  anglaise prétendument dégradés par un sed `boolean`→`bool` est close
  — aucun tel commentaire n'existe dans `crates/`.
- **U-004 suivi perf** : `__txtFormatDecimal` alloue un `i8[]` de
  20 octets par appel (ex-scratch pile) — à surveiller au prochain
  passage bench ; si chaud, réintroduire un scratch pile sûr.
- **Fuzz généreurs H2/H3** (`ast_gen`/`hir_gen`) : après l'oracle
  d'invariants (landé), valeur réelle — M-L chacun.

### Helpers / factories disponibles (référence)

```rust
// crates/5-stdlib/axle_stdlib/native/handles.rs
// crates/5-stdlib/axle_stdlib/native/diagnostics.rs
pub fn invalid_handle_for(class: &str) -> String;
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(id: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(id: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(id: i64, raise: HandleRaise, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_some_or_raise<T, R>(id: i64, raise: HandleRaise, not_found_msg: &str, default: R, f: impl FnOnce(&T) -> Option<R>) -> R;
pub fn with_locked<T: Send + Sync + 'static, R>(id: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(id: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(id: i64);

// HandleRaise factories
HandleRaise::io("File")               // IOException
HandleRaise::illegal_argument("X")    // IllegalArgumentException
HandleRaise::no_such_element("Map")   // NoSuchElementException
HandleRaise::parse("Pattern")         // ParseException
HandleRaise::index_out_of_bounds("X") // IndexOutOfBoundsException

// crates/4-runtime/axle_runtime/src/ffi/marshal/{mod,exception}.rs
impl AxleString {
    pub fn empty() -> Self;
    pub fn from_rust(s: String) -> Self;
    pub fn as_str(&self) -> &str;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
impl AxleException {
    pub fn raise(kind: &str, message: &str) -> Self;
    pub fn io_exception(msg: &str) -> Self;
    pub fn parse_exception(msg: &str) -> Self;
    pub fn no_such_element(msg: &str) -> Self;
    pub fn index_out_of_bounds(msg: &str) -> Self;
    pub fn file_not_found(path: &str) -> Self;
}
```

---

### Hiérarchie d'exceptions (référence rapide)

```
Throwable                                         [runtime/lang]
├── Error                                         [runtime/lang]
│   ├── OutOfMemoryError                          [pas encore exposé]
│   └── StackOverflowError                        [pas encore exposé]
│
└── Exception                                     [runtime/lang]
    ├── RuntimeException                          (unchecked)
    │   ├── NullPointerException
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    │
    ├── IOException                               (checked)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    │
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```

---

## Sprint-11 remediation — deferred/open

Findings from the sprint-11 consolidation audits that are **not** closed in this
remediation pass — each needs a sema/runtime decision, an @architect call, or a
repro test before it can land. Recorded here so nothing is lost when the audit
blocks are pruned. Each line is `severity · file:construct · why deferred`.

- 🟡 S3 · perf codegen/linker — the genuinely-open items surviving the
  `audit/sprint-11/perf/{codegen,linker}/` fiches (`libaxle_stdlib.a`'s
  optional `net` feature inflating the on-disk archive / build time — measured
  to NOT reach the final linked binary, `--gc-sections` already prunes it;
  `stdlib.bc`/`runtime.bc` built at `-O0`; RELR deferred on the glibc floor;
  `.a` runtime `target-cpu=generic` for the residual non-inlined native-IR
  calls; `.eh_frame` on 100%-`nounwind` binaries; `internal_linkage_default`
  default; three under-fed LLVM metadata findings) are tracked with their
  blocking reason in [`optimisations.md`](optimisations.md) §"Sprint-11 perf
  codegen/linker — reste à faire". Everything else in those fiches (function-grain
  sections via `post_link`, ICF `--icf=safe`, `-Wl,-O2`, `--build-id=none`,
  `RelocMode::Static`/`-no-pie` for the final ELF executable, and — landed
  this pass — refcount inc/dec as inline `atomicrmw`, the arena bump-alloc
  fast path, and the `Shared`/`Weak` free/downgrade/upgrade + string
  free/length leaves folding in as `available_externally` via
  `axle_codegen_kernel::NativeIrRegistry`) is landed.
- 🟠 S2 · `codegen/hir_codegen/control.rs:39-60` (`null_coalesce`) + `.../loops/match_expr.rs:104` — mixed-width `match`-arm / branch phi coercion; blocked on the sema policy for arm/branch width unification (question for @architect/sema).
- 🟠 S2 (architectural) · `codegen/alloc` S2-001 residual — letting `FreeArray` carry a *huge* `free_size` so element cleanup **and** huge-tier release compose on one path (today sema keeps huge owning-arrays on `DropArray`, so the matrix hole is closed by routing, not a composing emitter); needs sema-routing + `FreeArray`-variant + runtime coordination. No active bug. (The S1 array-teardown blockers this residual sits on top of are fixed: buffer-free is the single tier-aware `codegen/hir_codegen/alloc/tier_resolver.rs::emit_buffer_free(base, free_size)`, the `FreeArray` loop counter is an entry-block alloca, and the huge base/size are reconciled in `codegen/hir_codegen/alloc/{array_free,free}.rs`.)
- 🟡 S3 (CONV-001, field-surface) · `codegen/alloc/heap.rs` `invoke_ctor` S3-002 — codegen walks the base-class chain to resolve a subclass's inherited ctor; stamping `effective_ctor: Option<FunctionId>` needs a new field on `HirTypeDef::Class` (~100+ construction sites) + a sema pass ordered after the ctor registry. Borderline (reads type-table fields, not `match &kind`), low risk today; deferred.
- 🟡 S3 (design-contraindicated) · `codegen/alloc/free.rs` `lower_free` S3-003 — the audit's proposed E07xx rejection of `free(arr)` on an ownership-bearing array collides with the documented `E0512`-reserved design (owned arrays are *rewritten* to `FreeArray`, no diagnostic). Open question is whether an *explicit* user `free(arr)` correctly routes to `FreeArray` or slips through as a leak — needs a sema drop-insertion/free routing trace, not a diagnostic. Do not add a rejecting E07xx.
- 🟠 S2 (unsound-as-framed) · `codegen/mem/index/gep.rs` S2-002 — `Checked` bounds policy is dropped for a const-count buffer passed as a `HeapOwned<T>` param. The framed fix (`HirParameter.static_buf_count` mirroring `HirLocal`) is **unsound**: a param has no single compile-time count (one callee, many call sites with different N). Sound alternative = sema stamps `Elided` where codegen can't recover the length (bounds-policy pass, no user-visible gain). Not a live memory bug — the GEP shape is correct, the check merely unenforced.
- 🟢 S4 · `codegen/builtins/bits.rs` `lower_abs` F7 — clean delegation to `lower_unary_intrinsic` needs a param-object (call label `LL_ABS` vs `LL_NOOP`, `LLVM_ABS_NO_VALUE` vs `bit_intrinsic_no_value`, width-derivation-from-operand + `bits ∈ {8,16,32,64}` guard vs the fixed-width equality check + poison-arg). Churn/risk exceeds the S4 dedup value; `lower_abs` already lives beside the integer intrinsics in `bits.rs`.
- 🟢 S4 (latent) · `codegen/expr/numeric.rs` OPS S2-01 residual — the width-coercion helpers (`coerce_to_float` always `sitofp`; `match_int_width` `sext` unless `i1`) assume signed scalars and do not receive the per-operand `ScalarSignedness` stamp (the `arith`/`cmp` sites already read it). No active bug (Axle has no unsigned scalar; `char` codepoint `< 2^31` so `sext == zext`). Thread the stamp into `coerce_numeric` the day an unsigned scalar lands.
- 🟡 S3 (@architect) · `codegen/ctx` cache carriers S3-001 — model the per-block caches as named *categories* (`Value` / `Pointer` / `PendingStore`) on `BlockCacheRegistry` so the membership of each cache-clear op lives once (one hand-maintained list remains after the S2-001 delegation landed). A registry-API design change.
- 🟡 S3 (@tests) · `codegen/ctx/cache_api.rs` S3-002 — the cache-invalidation surface has no unit tests; they need a positioned-builder `ProgramCodegen` harness that does not exist in scope, so authoring blind risks a non-compiling test module. Deferred to a harness pass.
- 🟢 S3 (optional/CONV-011) · `codegen/ctx/program_codegen.rs` S3-004 — extract the 3-pass `compile` driver + `should_skip_body_emission` to `ctx/compile.rs` as `compile::run(cg, hir)` (transformation-over-carrier reads as a free function). Not a hard violation — judgment; deferred.
- 🟠 S2 (leak, @concurrency/@architect) · `codegen/concurrency/thunk.rs` `emit_ctor_alloc_call` F-01 — a `spawn new Class()` whose ctor throws leaks the libc-malloc'd `self_ptr`. The result is `HeapOwned(User(id))`, which routes through `widen_value_to_i64` (`build_ptr_to_int`) with **no** exception poll — not the composite `throw_bb` guard the audit first described. A correct fix gates a `symbol::FREE` on `axle_has_exception()` right after the ctor call inside `emit_ctor_alloc_call` (skipping `stamp_tag`): a CFG-diamond change with S1 double-free risk that needs the integration corpus to validate. Deferred.
- 🟡 S2 (contractual) · sema `assignability` F1 — implicit integer narrowing is accepted while `float→int` is rejected (asymmetry); a documented-contract semantic decision to confirm.
- 🟠 S2 · sema `hir_passes` — `array_idioms` alias map misses sub-expression reassignments (potential memcpy-overlap); LICM/CSE/strength-reduce assume non-trapping integer arithmetic; TRE lets owned-heap body locals ride on `drop_insertion` placement — all à confirmer with repro samples.
- 🔴 S1 (à confirmer) · sema `drop_insertion` (`peel_to_local`) F1 — a single-owner backing initialised by field/index projection (`let b = obj.buf`) is not recognised as an alias → potential double-free; needs a compile_pass/integration repro to decide reachability.
- 🟡 S3 (à confirmer) · `codegen/hir_codegen/aggregates/drop_enum.rs:140` + `enum_ctor.rs:79`/`match_enum.rs:35` — enum drop frees only `string` payloads (other owned payloads leak) and `disc as u64` truncation can alias discriminants; needs the sema gate confirmed (else E0xxx or a stamped fact).
- 🟠 S2 (contract-hole) · `CONTRACT_DROP_REFCOUNT` F1 — `DropEnumPayload` "owning field" criterion re-derived in codegen (CONV-001); the fact should be stamped by sema.
- 🟡 S2 · sema `hir_checks/ownership/borrow_escape.rs:132-144` — `is_escapable_ref` omits dynamic `Array`; a `mut` param mutated via method can raise a false E0281 (the two docs disagree); à confirmer what a `borrowed [T]` param lowers to.
- 🟠 S2 (needs @architect/@lsp) · sema `hir_builder/pipeline/orchestrate.rs:100-104` — the `inline_trivial` flag doubles as the LSP-mode proxy across three sites; proposed `AnalysisMode { Codegen, Editor }` touches `AnalyzeOptions`/`LowerCtx`.
- 🟠 S2 (à confirmer) · `codegen/hir_codegen/aggregates/struct_init` F1/F2 — a brace-literal on a class gets `__type_id` tag 0 and omitted fields leave a non-nullable pointer slot null; no sema guard rejecting `Name { … }` on a class was found — needs a sema gate / E0xxx.
- 🟠 S2 (à confirmer) · `codegen/hir_codegen/ops` (shifts) — shift-amount poison/UB not guarded; à confirmer whether sema enforces the shift-range rule.
- 🟡 S2/S3 (à confirmer) · `CONTRACT_TYPE_LAYOUT` F1/F2/F3 — type alias is an opaque newtype not a transparent alias (doc overstates); `HeapWeak<HandleClass>` routes to the `ptr` arm instead of the `i64` handle arm (latent width mismatch); a re-declared `message` on a throwable subclass can move it off physical index 0; each à confirmer for reachability.
- 🟠 S2 · `CONTRACT_EFFECTS_MAY_THROW` F3 — anti-conservative skip-poll polarity: a `false`/missing `may_throw` verdict swallows an exception if the analysis did not run; assert `may_throw` ran before codegen.
- 🟡 S2 (structural drift) · `CONTRACT_ALLOC_TIER` S2-1 — alloc-tier (phase 5) and free-tier (phase 3) are decided by separate stampers/readers; have `alloc_routing` produce the array-buffer drop fact (or add a phase-5 re-classification `debug_assert`) to close the drift channel.
- 🟢 S4 (à confirmer) · `codegen/.../hash.rs:60-64` — local `SPLITMIX64_*` constants may duplicate a native `hashI64` finaliser in `axle_runtime`/`axle_stdlib` (SSOT to merge if a native one exists).
- 🟡 S2 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` (match audit F3) — the match result type is the first NON-`Error` arm's body type (poison-by-Error now fixed); a full **LUB** across arm types (so `match` on sub/super-class arms is order-independent) is still open — needs an `assignability`-driven join, @architect call.
- 🟡 S3 · sema `type_def/enum_.rs::eval_const_int`/`apply_bin` vs `int_eval::try_eval` (types audit F3) — two const-int evaluators (AST-side for enum discriminants, HIR-side for expressions) must stay operator-for-operator in lockstep (e.g. `ShiftRight` → `checked_shr`); no watchdog enforces it. Extraction assessed as net-negative: the two operate on different op-enum shapes (AST `BinaryOp` vs HIR split `ArithOp`/`BitOp`) with deliberately different width policies (enum folds whole-expr in i64; `int_eval` width-checks every intermediate), so a shared table would need an AST/HIR op-bridging layer that adds drift surface rather than removing it. The lockstep is documented in-code (`apply_bin` "same checked discipline as int_eval", `eval_const_int` width-policy doc). Revisit only if a third const-int evaluator appears.
- 🟡 S3 (à confirmer) · sema `hir_builder/expr/coerce/type_ops.rs:146` (coercion audit) — the raw-`ptr` `unsafe` cast gate keys on `HirType::Ptr` only; a `Nullable<prim>` structural reinterpret escapes it. Broadening to `Nullable` is unsafe as-is: `peel_class_id` peels `Nullable`, so a managed `dog? as Animal?` upcast also classifies as `Reinterpret` and would be wrongly forced into `unsafe`. Routing confirmed: managed nullable class casts are caught by `classify_user_cast` (both sides `peel_class_id().is_some()`) *before* `classify_cast`, so the structural hole is isolable — only a pair where at least one side has no class id reaches `classify_cast`'s `is_reinterpretable_ptr` arm. A safe gate would fire on unsafe only when the cast was NOT classified by `classify_user_cast` (a provenance flag) AND `from != to`. Still needs confirming whether `Nullable<prim>` is a constructible *value* (the type resolver accepts `i32?`, but no assignability path was found that wraps a bare primitive into it) before touching the gate — @architect.
- 🟡 S3 · sema `hir_builder/stdlib_class/instantiate/mod.rs` F-10 (stdlib synthesis audit) — a generic instantiation substitutes the field layout twice, independently: `substituted_fields` over `HirTypeDef::Class.fields` and `clone_field_layout` over `naming.sigs.field_layouts`. Both apply the same `substitute(&ty, resolved_args)` but nothing locks them order-for-order/type-for-type; a divergence would give codegen inconsistent GEP offsets between the two reads. No check validating `fields ↔ field_layouts` was found. Reco: derive one from the other, or a single `substitute_layout_pair` producing both from one source.
- 🟡 S4 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` F9/D3 (match-lowering audit) — three near-identical `HirPattern::Or` descent walkers (`pattern_is_irrefutable`, `collect_covered_variants`, `collect_bool_literals`, plus `pattern_covers_null`) each re-roll the branch recursion. A generic `fold_or<T>` was considered but the four differ in shape (two `any`-fold `bool`, two accumulate distinct mutable state), so a single fold fits none cleanly. Left as-is; revisit if a fourth walker or a typed `Exhaustive | MissingEnum | Unknown` verdict lands.
- 🟠 S2 · sema `hir_passes/async_lowering/frame.rs:100-113` + `mod.rs:106` (AS-1) — the async frame teardown list (`async_owned_string_fields`) covers only FFI-string fields; a heap-owned class/array local hoisted onto the frame leaks on `axle_future_cancel` (the frame is a headerless `Struct` with no synthesised dtor, and the arms' drop statements never run on a mid-suspend cancel). Fix = generalize the teardown list to all heap-owned frame fields (codegen, typed by tier) OR reject a heap-owned non-trivially-droppable local live across a suspend in `async_check` (needs a liveness-across-await analysis; a naive gate risks false-positive regressions on legitimate async bodies) — @concurrency/@architect + repro.
- 🟢 S3 · sema `hir_analyses/may_throw.rs:67-107` + `ffi_string_ownership.rs:55-114` (S3-001) — the `(class,method)→FunctionId` + ctor lookup tables are rebuilt independently in ≥3 passes (`may_throw`, `ffi_string_ownership`, `hir_passes::escape`); extract one shared `MethodResolution { method_fids, ctor_by_type }` builder so the `MethodId.0 = index` invariant lives in one place (cross-pass refactor).
- 🟢 S4 · sema `hir_analyses/mod.rs` (S4-002) — stamping passes alternate `compute` vs `run` entry names with no convention; unify to `run` everywhere (a partial rename worsens the split — the 7 `compute` passes outside this scope must move in the same pass).
- 🟢 S3 · sema `hir_checks/trait_conformance.rs` (D-02) — `check_class_against_trait` (error-pushing, one iface) and `class_conforms` (bool, full closure) share the resolve+signature loop; a shared `classify_slot`/`iter_class_trait_violations` helper must **preserve** that the bool path does NOT gate on `impl_throws_within_contract` (else generic-bound structural satisfaction would newly reject throws-beyond-contract — a behaviour change).
- 🟢 S3 · sema `hir_passes/self_tail_call/{mod.rs:200,rewrite.rs:84,rewrite.rs:160}` (S3-3) — the full `HirStmtKind` pass-through arm is enumerated three times in one pass; collapse behind a `classify_stmt → {TailReturn, IfBranch(..), Other}` classifier (TRE-sensitive; the three non-pass-through arms genuinely differ — count vs mutate vs else-if link).
- 🟢 S4 · sema `hir_passes/*/tests` (S3-5/D4) — near-identical fixture builders (`local`/`arith`/`lit`/`param`/`while_loop`) copied across every pass's test module; a shared `hir_passes::test_fixtures` helper shrinks the copy-paste (test-only, no production change).
- 🟢 S3 · sema call-dispatch `hir_builder/expr/dispatch/calls/method.rs` residuals — (a) `value.staticMethod()` drops the value receiver's side effects (`getThing().staticMethod()` loses the `getThing()` eval); needs a language-policy call (reject with a `::` hint vs sequence the receiver as a block-expr) — @architect/@diagnostics; (b) generic subst along `base_chain` for an inherited generic method reordered at `extends B<V,U>` (à confirmer Axle even allows type-param reordering at inheritance); (c) `BuiltinClass::notAMethod()` — emit a targeted `method_not_found` on the builtin class instead of the `lookup_type` fall-through (diagnostic quality). *(The `finish_method_call` extraction that unified the two method-call tails and closed the static-path missing-generic-subst asymmetry landed in this pass.)*
- 🟢 S3 · sema `hir_builder/pipeline/orchestrate.rs:85` (`build` 6 positionals; `multi`/`set_base` positional bools) — group the workspace identity into a `WorkspaceLayout { crates, shape, crate_names, root_bin }` param-object and replace the positional bools with `BuildShape`/`IdView` enums (CONV-013/14/15); sibling of the `AnalysisMode` item above, deferred with it.
- 🟠 S2 (needs @architect) · sema `hir_passes/escape/collector.rs` ↔ `escape/arena/escape.rs` (escape audit S2-02) — the two escape-position walkers enumerate the same HIR positions with different `mark` semantics (stack: `mark_if_heap`; frame: `mark_frame`/`place_child`), parity held by comment not construction. A missed position on the arena side is a UAF (an alloc promoted to arena while it frame-escapes). Fix = extract a shared `EscapePositions` iterator that enumerates once, each pass supplying its `mark` — genuinely @architect-scale (the semantics differ, so the extraction must preserve the stack-vs-frame distinction); a shallow structural parity test would not catch a real divergence, so deferred rather than half-covered.
- 🟢 S3 · sema `hir_builder/ctx/lower_ctx.rs` (LowerCtx audit S2) — `LowerCtx`'s 19 fields span 3 cohesive clusters (`GenericInstState {instances, param_bounds, trait_impl_self, depth}`, `CrateResolution {current, dep_aliases, exports}`, `LowerFlags {is_stdlib_module, inline_trivial, require_main, strict_error_model}`) that should become `Default`-constructible sub-structs so `new()` shrinks per cluster. Deferred: the field accesses spread across `stdlib_class/instantiate/*` and crate-resolution sites (not localizable to `lower_ctx.rs` alone), so it fails the "green + localized" bar and must be staged with the file split (already tracked above).
- 🟢 S3 · sema `hir_builder/stmt/{exceptions,var_decl}.rs` (LowerCtx audit S3) — a `declare_storage_local` carrier method (alloc + `current_locals.push` + `scope.declare`) was proposed to fold the 3 backing-storage-binding sites. Deferred: `push_local` already centralizes the `HirLocal` construction for `lower_catch`/`lower_resource`, while `var_decl` needs a raw push (stamps `static_buf_count`) and `lower_catch` declares inside a `with_scope` closure — the three genuinely diverge, so one helper would cleanly serve at most one site without reducing the triplication the finding targets.
- 🟢 S3 · sema `hir_checks/ownership/flow/walk/stmt.rs:32,116` (ownership audit S3-5) — the flow walk does not truncate at `Return`/`Throw`: statements after a diverging stmt still mutate the lattice, so a `consume` in dead code after a `return` can be flagged (over-reports, the safe side — never a missed escape). Fix = thread a `diverged` flag and skip lattice mutation (still descend for nested-block local collection) past an unconditional diverge; pairs with the deferred E0507 (free-in-unreachable-branch) work, so staged with it.
- 🟢 S3 · sema `hir_passes/drop_insertion/mod.rs` (drop audit F7) — `mod.rs` holds `run` + `rewrite_function` + the full `Walker` struct + shared predicates (CONV-019 says a `mod.rs` is wiring + re-exports). Under the 450 production cap (≈407), so organic: extract the driver into `driver.rs`/`walker.rs`, leaving `mod.rs` the `mod`/`pub use` + shared predicates.
- 🟡 S3 · sema `hir_passes/drop_insertion` (drop audit F8) — a possessing binding declared inside a value-block in a **for-init** (`for (let n = match k {…}; …; …)`) is never passed to `rewrite_value_blocks` (the `ForLoop` arm is a no-op there, and the manual init routing goes straight to `handle_stmt`), so its cleanup is not inserted → rare leak (memory-safe; symmetric with the documented `Synchronized.lock`/`ForOf.iterable` omissions). Fix = rewrite the value-blocks of `s.init` in the `ForLoop` arm of `handle_stmt`, or fold it into the documented omission strategy.
- 🟢 S4 · sema `hir_passes/escape/collector.rs`/`arena/escape.rs` (escape audit S3-03) — `visit_block` marks the queue-expression of *every* nested block as escaping, not just a function-body tail (conservative, sound; costs perf — an alloc that could be stack/arena stays heap when it is an inner `{ … }` tail). Refine only under a measured bench (→ @perf); needs threading an `is_fn_body_tail` bit.
- 🟢 S4 · sema `hir_builder/synth_dtor` (ctor/dtor audit S2-001) — an explicit `drop()` owns all its cleanup (the synthesiser appends no per-field free to an explicit dtor, doc realigned). A heap field a user forgets to release in an explicit `drop()` therefore leaks with no diagnostic; an optional warning/E0xxx ("owned heap field not released in explicit `drop()`") needs a code allocation + diagnostics design — @diagnostics.
