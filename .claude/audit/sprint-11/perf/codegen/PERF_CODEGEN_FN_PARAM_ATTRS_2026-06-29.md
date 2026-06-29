# Perf codegen — Attributs fn/param LLVM

**Date:** 2026-06-29
**Lens:** perf

> Audit ciblé : attributs LLVM de fonction / paramètre **sous-exploités** dans
> `crates/axle_codegen/src/hir_codegen/optimization/attrs/`. Chaque attribut
> proposé est adossé à un **fait déjà stampé en sema** (ou stampable sans
> nouvelle analyse coûteuse) — un attribut non prouvé serait de l'UB
> (« noalias est le plus miscompile-prone », `param_abi_attrs.rs:24`). On ne
> propose ici aucune modification : on relève le manque, le fait sema qui
> l'autorise, et l'optimisation LLVM débloquée. **Aucune édition de code.**

---

## Résumé

L'infrastructure d'attributs est mûre côté codegen (table runtime riche,
`memory(...)` typé LLVM 18, `noalias`/`nonnull`/`noundef` param, `nounwind`/
`willreturn`/`mustprogress`/`cold` fn). Les faits sema disponibles (ownership
keyword `Borrowed`/`Owned`/`Mutable`, `is_nonnull_pointer`, layout du pointee,
purity `ReadOnly`) sont **plus riches que ce que les appliers consomment**.
Les manques sont concentrés sur la *frontière des pointeurs* (deref-ability,
read-only-ness, capture) et sur la *position de retour*.

| Prio | Finding | Attribut manquant | Fait sema porteur |
|---|---|---|---|
| **P1** | F1 | `dereferenceable(N)` sur params pointeur non-null | `is_nonnull_pointer` + pointee sizé |
| **P1** | F2 | `readonly` sur params `borrow<T>` | `OwnershipKind::Borrowed` |
| **P1** | F3 | `nocapture` sur params `borrow<T>` | sémantique borrow (ne survit pas l'appel) — *à confirmer* |
| **P2** | F4 | `align N` sur params pointeur | alignement datalayout du pointee |
| **P2** | F5 | `nonnull` en **position retour** (fn renvoyant `own/shared/borrow<T>`) | `is_nonnull_pointer(effective_return_type)` |
| **P2** | F6 | `memory(argmem: read/write)` (raffinement) | purity ne produit jamais `ArgMem*` |
| **P3** | F7 | `noalias` + `dereferenceable` en position retour (alloc fraîche) | retour `own<T>` unique — *à confirmer* |
| **P3** | F8 | `hot` (pas de `@hot`/`hot_functions`) | annotation source absente |
| **P3** | F9 | `writeonly` sur out-params | pas de champ `ParamAbiAttrs` ni d'analyse mutation |
| **P3** | F10 | `mustprogress` dissocié de `willreturn` | `termination` les lie 1:1 |

**Soundness des attributs actuellement émis :** aucun attribut clairement
unsound détecté (voir §Soundness). Deux **drifts de doc** (CONV-035) relevés
en annexe (commentaires `declare.rs` / `runtime_attrs.rs` périmés vs code).

---

## Findings

### [P1] — **param_attrs/nullness.rs:35-53**, `dereferenceable(N)` jamais émis sur les params pointeur non-null

- **Attribut manquant** : `dereferenceable(N)` (et `dereferenceable_or_null(N)`
  pour `Nullable<T>`) sur chaque slot pointeur. L'applier `nullness::apply`
  pose `nonnull` + `noundef` mais s'arrête là ; le commentaire
  (`nullness.rs:11-13`) note explicitement que `dereferenceable` est *différé*
  « it requires `size_of(T)` ». L'API existe pourtant déjà :
  `attr::api::add_param_dereferenceable` (`ctx/attr/api.rs:150-166`,
  marquée `#[allow(dead_code)]` — *aucun call site*) et la constante
  `PARAM_DEREFERENCEABLE` (`ctx/attr/names.rs:33`).
- **Fait sema qui l'autorise** : `HirType::is_nonnull_pointer()` (le prédicat
  SSOT lu par `param_abi_attrs::derive`, `param_abi_attrs.rs:129`) garantit que
  `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>` pointent vers
  un `T` **complet et alloué**. Pour un pointee de layout fixe, exactement
  `size_of(T)` octets sont déréférençables. `size_of(T)` est calculable côté
  codegen via le `type_mapper` que `declare.rs:24-27` utilise déjà pour bâtir
  la signature. Donc : `nonnull` (déjà stampé `abi_attrs.nonnull`) + layout
  connu ⇒ `dereferenceable(size_of(T))`. Pour `Nullable<T>` :
  `dereferenceable_or_null(size_of(T))`.
- **Gain attendu** : LLVM peut **hisser et spéculer les loads** depuis le param
  hors d'une boucle (LICM) sans avoir à prouver la déréférençabilité — c'est
  précisément le déblocage que vise la doc (`attrs-param.md:49` : « let LLVM
  hoist loads from these params out of loops, CSE between loads/stores, and
  vectorise copies »). Sans `dereferenceable`, un `for i { use(p.field) }` ne
  peut hoister le `load p.field` car LLVM ignore si `p` est lisible sur tout le
  domaine. C'est le manque param le plus net et le plus sûr.
- **Périmètre/garde** : ne s'applique qu'aux pointees **sizés** (struct user,
  primitive boxée). Un `Array { .. }` (pointeur sur premier élément, taille
  dynamique) ⇒ pas de `N` statique, on s'abstient. `String` idem.
- **Réf** : `attrs-param.md:13-14`, `api.rs:146-166`, `param_abi_attrs.rs:129`.

---

### [P1] — **param_attrs/ (aucun applier `readonly`)** vs **param_abi_attrs.rs:67-73**, `readonly` jamais émis sur les params `borrow<T>`

- **Attribut manquant** : `readonly` en **position paramètre** sur les pointeurs
  passés par borrow immuable. Aucun applier ne l'émet — `param_attrs/mod.rs`
  ne câble que `annotated` (noalias) et `nullness` (nonnull/noundef) ; il
  n'existe ni constante `PARAM_READONLY` dans `ctx/attr/names.rs` (lignes 30-33
  : seulement `nonnull`/`noundef`/`noalias`/`dereferenceable`) ni champ
  `readonly` dans `ParamAbiAttrs` (`axle_hir/.../binding.rs:77-103` — 3 champs).
  La doc le liste pourtant comme attendu : `attrs-param.md:15` « `readonly` —
  borrowed params (read-only) — ownership keyword ».
- **Fait sema qui l'autorise** : `HirParameter.ownership: OwnershipKind`
  (`binding.rs:34-52`) porte `Owned` / `Borrowed` / `Mutable`. Un
  `OwnershipKind::Borrowed` est un emprunt **immuable** : la fonction appelée
  n'écrit jamais à travers ce pointeur. `param_abi_attrs::run` a déjà l'enum en
  main (`param_abi_attrs.rs:70`, il s'en sert pour la règle structurelle
  `noalias`) — il pourrait stamper un `readonly` au même endroit. La sémantique
  LLVM de `readonly`-param est *par-pointeur* (la fonction n'écrit pas via CET
  argument, même si elle écrit la même mémoire via un alias), donc compatible
  avec le fait qu'Axle ne rejette pas l'aliasing mutable.
- **Gain attendu** : LLVM apprend que l'appelé **ne clobbe pas** la mémoire
  pointée via ce param ⇒ il peut **CSE / hoister des loads autour de l'appel**
  et garder en registre une valeur lue avant l'appel. Sur une hot path
  `f(borrow data); use(data.x)` répétée, élimine les recharges défensives.
  Combiné à F1 (`dereferenceable`) c'est le couple « load hoist + no-clobber ».
- **Réf** : `attrs-param.md:15`, `param_abi_attrs.rs:67-73`,
  `binding.rs:34-52`.

---

### [P1] — **param_attrs/ (aucun applier `nocapture`)**, `nocapture` jamais émis

- **Attribut manquant** : `nocapture` en position paramètre. Aucune constante
  `PARAM_NOCAPTURE` (`names.rs:30-33`), aucun applier. La doc l'annonce comme
  « (future) » adossé à l'escape analysis (`attrs-param.md:12`).
- **Fait sema qui l'autorise** : la sémantique du borrow. Un
  `OwnershipKind::Borrowed` (`binding.rs:34-52`) est un emprunt dont la durée de
  vie **ne dépasse pas l'appel** — il n'est pas censé être stocké dans une
  structure heap ou renvoyé. Si Axle interdit la capture d'un borrow (à vérifier
  contre les règles de borrow du `memory/ownership`), alors `nocapture` est
  prouvable sur tout param `Borrowed` pointeur. **L'escape analysis existante
  ne stampe RIEN au niveau paramètre** : `hir_passes/escape/mod.rs` ne suit que
  les nœuds `HeapAlloc` (collecte ligne ~209, `promote_stack_allocations`
  ligne ~181) pour la promotion stack/arène, jamais une info par-paramètre.
- **Gain attendu** : `nocapture` est l'un des attributs les plus puissants pour
  l'alias analysis — il dit que le pointeur ne « fuit » pas au-delà de l'appel,
  ce qui débloque le **store-to-load forwarding à travers l'appel**, la
  promotion d'allocas du *caller* en registres (mem2reg/SROA) malgré le passage
  par adresse, et la DCE de stores morts. Très rentable quand un appelant fait
  `let buf = …; f(borrow buf); buf.x = …` : sans `nocapture`, LLVM suppose que
  `f` a pu mémoriser `&buf` et bloque toute optimisation locale de `buf`.
- **à confirmer** : que le système de types Axle interdit bien de stocker /
  renvoyer un `borrow` (sinon `nocapture` serait unsound). Pour `own<T>` (la
  fonction prend possession et peut stocker) ⇒ **pas** `nocapture`.
- **Réf** : `attrs-param.md:12`, `escape/mod.rs:181-227`, `binding.rs:34-52`.

---

### [P2] — **param_attrs/nullness.rs (pas d'align)** + **names.rs:30-33**, `align N` jamais émis sur les params pointeur

- **Attribut manquant** : `align N` en position paramètre. Pas de constante
  `PARAM_ALIGN`, pas d'API `add_param_align`. Listé attendu :
  `attrs-param.md:17` « `align N` — pointer params with known alignment —
  datalayout lookup ».
- **Fait sema qui l'autorise** : sous opaque pointers LLVM 18, le type pointé
  est **effacé du type du pointeur** — LLVM ne connaît plus l'alignement ABI du
  pointee sauf si on le stampe. L'alignement de `T` est déterministe via le
  datalayout (même source que le `type_mapper` de `declare.rs:24-27`). Pour tout
  param `nonnull` (`abi_attrs.nonnull`), `align align_of(T)` est sain.
- **Gain attendu** : permet à LLVM d'émettre des **load/store alignés** et de
  **vectoriser** sans préambule de scalarisation pour alignement inconnu ; sans
  l'info, le LoadStoreVectorizer suppose le pire et retombe sur le chemin
  scalaire. Complète F1/F2 sur la même hot path de boucle.
- **Réf** : `attrs-param.md:17`, `declare.rs:64-65`.

---

### [P2] — **functions/declare.rs:200-213** (`apply_nounwind_if_pure`) / **return_policy.rs:23-35**, `nonnull` jamais posé en **position retour**

- **Attribut manquant** : `nonnull` (position `AttributeLoc::Return`) sur les
  fonctions user dont le type de retour est un pointeur non-null
  (`own/shared/weak/borrow/arenaref<T>`). `add_return_enum` existe
  (`api.rs:171-183`) mais n'est appelé **que** par `runtime_attrs` pour
  `RET_NOALIAS` sur les allocateurs (`runtime_attrs.rs:409-411`). Aucun chemin
  user-fn ne pose d'attribut retour : `declare.rs` n'appelle jamais
  `add_return_enum`.
- **Fait sema qui l'autorise** : `effective_return_type(f)` (déjà calculé
  `declare.rs:21`, lu de `f.effective_return_type`) passé à
  `HirType::is_nonnull_pointer()` — le **même prédicat SSOT** que pour les
  params (`param_abi_attrs.rs:129`). Une fn renvoyant `HeapOwned<T>` ne renvoie
  jamais null (un empty est une erreur de typage, cf. `attrs-param.md:24-32`).
- **Gain attendu** : **élimination des null-checks au site d'appel**. Tout
  `let p = make(); if p == null { … }` (ou les guards implicites de déréf) se
  replie : LLVM prouve `p != null` ⇒ suppression de branche, meilleure
  prédiction, dévirtualisation/inline plus agressif derrière.
- **Réf** : `api.rs:171-183`, `return_policy.rs:23-35`, `param_abi_attrs.rs:129`.

---

### [P2] — **functions/declare.rs:148** (`add_fn_memory_effect`) ↔ **purity.rs:54-71**, `memory(argmem: …)` jamais produit (raffinement)

- **Attribut manquant** : les variantes `memory(argmem: read)` /
  `memory(argmem: write)`. Le packer LLVM les supporte déjà
  (`api.rs:106-107` : `ArgMemRead => (READ,0,0)`, `ArgMemWrite => (WRITE,0,0)`),
  mais la passe **purity ne les émet jamais** : `classify_function`
  (`purity.rs:57-65`) ne produit que `None`, `ReadOnly`, ou `Unknown`. Une fn
  lisant la mémoire est classée `ReadOnly` ⇒ `memory(read)` = « peut lire
  *toute* mémoire » (argmem + inaccessible + other, cf. `api.rs:104`), alors
  qu'une fn dont les seuls accès passent par ses params pointeur mériterait le
  plus précis `memory(argmem: read)`.
- **Fait sema qui l'autorise** : `is_read_only_expr` / `is_pure_arith_leaf`
  (`purity.rs:131-138`) savent déjà qu'un corps ne lit que via field/index/
  deref de params/locals — si l'analyse distinguait « accès uniquement via
  param pointeur, aucun global, aucun deref de capture », elle pourrait stamper
  `ArgMemRead`. C'est un raffinement de la passe existante, pas une nouvelle
  analyse.
- **Gain attendu** : `memory(argmem: read)` dit à LLVM que la fn **ne touche pas
  les globals ni la mémoire inaccessible** ⇒ un appel n'invalide pas le cache de
  loads de globals chez l'appelant (meilleur mod/ref, hoist/CSE autour de
  l'appel). Plus fin que `memory(read)` qui force LLVM à supposer que tout est
  lu. Gain réel mais inférieur à F1-F3 (concerne surtout les helpers purs).
- **Réf** : `api.rs:98-111`, `purity.rs:54-71`, `declare.rs:139-148`.

---

### [P3] — **functions/declare.rs / return_policy.rs**, `noalias` + `dereferenceable` en position retour pour les allocations fraîches

- **Attribut manquant** : `noalias` (+ `dereferenceable(size_of(T))`) en
  position retour sur les fns renvoyant un `HeapOwned<T>` **fraîchement alloué**
  (constructeurs, factories). Aujourd'hui seul le runtime obtient
  `returns_noalias` (`runtime_attrs.rs:33,409`).
- **Fait sema qui l'autorise** : un retour `own<T>` est une **propriété unique**
  ; si la valeur provient d'une allocation interne, le pointeur ne peut aliaser
  aucun autre pointeur vivant chez l'appelant. C'est exactement la raison pour
  laquelle les allocateurs runtime portent `returns_noalias`
  (`runtime_attrs.rs:30-33` « critical for vectorising `out[i]=a[i]*b[i]` ») —
  une factory user a la même propriété.
- **Gain attendu** : CSE inter-allocations et vectorisation au site d'appel,
  comme pour `malloc`/`calloc`.
- **à confirmer** : le cas « la fn renvoie un `own<T>` reçu en paramètre »
  (move-through) — le retour aliase alors le pointeur passé par l'appelant. Avec
  sémantique de move stricte (l'appelant a cédé l'ownership) c'est sain, mais ça
  doit être confirmé par l'analyse de flot ; sans cette preuve, ne poser que
  `nonnull` (F5, inconditionnellement sûr) et **pas** `noalias` retour.
- **Réf** : `runtime_attrs.rs:30-33,447-460`, `return_policy.rs:23-35`.

---

### [P3] — **functions/declare.rs:167-178** (`apply_cold_attr`) — pas de pendant `hot`

- **Attribut manquant** : `hot` au niveau fonction. `apply_cold_attr` lit
  `cg.hir.cold_functions` (peuplé par `hir_analyses::cold_fn`) ; il n'existe
  **aucun** `hot_functions` ni annotation source `@hot`, alors que la doc
  l'annonce (`attrs-fn.md:15` « `hot` | user `@hot` annotation »). Pas de
  constante `FN_HOT` dans `names.rs` (seulement `FN_COLD`, ligne 27).
- **Fait sema qui l'autorise** : aujourd'hui aucun — il faudrait une annotation
  source `@hot` (symétrique de `@cold`) ou un profil. Fait **absent**, donc
  finding de complétude, pas de gain immédiat sans nouvelle surface.
- **Gain attendu** : block-placement et branch-weights favorables (chemin chaud
  sur la ligne icache chaude). Marginal vs F1-F5 ; à traiter avec le système
  d'annotations.
- **Réf** : `attrs-fn.md:14-15`, `declare.rs:167-178`, `names.rs:24-27`.

---

### [P3] — **ParamAbiAttrs (binding.rs:77-103)**, `writeonly` jamais modélisé pour les out-params

- **Attribut manquant** : `writeonly` sur un param de sortie. Listé « (future,
  gated on param_mutation analysis) » (`attrs-param.md:16`). `ParamAbiAttrs`
  n'a aucun champ correspondant.
- **Fait sema qui l'autorise** : nécessiterait une analyse de mutation par
  paramètre (le param est écrit mais jamais lu avant écriture). `OwnershipKind`
  ne distingue pas « out » de « in-out » (seul `Mutable` existe). Faible valeur :
  un `Mutable` lit *et* écrit en général ⇒ pas `writeonly`. À garder pour plus
  tard.
- **Réf** : `attrs-param.md:16`, `binding.rs:34-103`.

---

### [P3] — **termination.rs:49-53**, `mustprogress` cloné sur `willreturn`

- **Attribut manquant (raffinement)** : `mustprogress` distinct de `willreturn`.
  `termination::classify` pose `must_progress = will_return`
  (`termination.rs:49-53`), et `will_return` n'est vrai que si la fn n'a **ni
  boucle ni récursion** (`termination.rs:42`). Or `mustprogress` est plus
  faible : une fn avec boucle qui fait du progrès observable (I/O, retour
  garanti) peut être `mustprogress` sans être `willreturn`.
- **Fait sema qui l'autorise** : une boucle bornée (idiome `monotonic_break`,
  borne affine reconnue) prouve le progrès. L'analyse termination est
  ultra-conservatrice ; la dissocier laisserait les fns à boucle simple obtenir
  `mustprogress`.
- **Gain attendu** : `mustprogress` autorise LLVM à supposer la terminaison des
  boucles sans effet ⇒ DCE de boucles mortes, hoist. Modéré, ciblé.
- **Réf** : `termination.rs:42-53`, `attrs-fn.md:18`.

---

## Soundness des attributs actuellement émis (revue)

Aucun attribut clairement **unsound** relevé. Points vérifiés :

- **`noalias` param structurel** (`param_abi_attrs.rs:67-73`) : posé seulement
  sur le **lone** pointeur `Owned` d'une fn. L'argumentaire (`param_abi_attrs.rs:18-37`)
  tient *parce que* `own<T>` = propriété unique : à l'entrée d'appel aucun autre
  pointeur vivant (y compris global) n'aliase. Deux+ pointeurs ⇒ pas de noalias
  structurel. **Sain.**
- **`nounwind` sur tout natif** (`declare.rs:200-213`) : justifié par (1) modèle
  de throw par polling (pas d'unwind LLVM) et (2) `extern "C"` + Rust ≥1.81
  (panic ⇒ abort, pas d'unwind à travers la frontière). **Sain.**
- **`readonly` (memory(read)) sur pollers d'exception**
  (`runtime_attrs.rs:85-107`) : `axle_has_exception` lit le slot thread-local et
  n'écrit rien ; les chemins de throw (`axle_native_throw`, `__axle_throw`) ont
  l'effet mémoire **par défaut** (full r/w, aucun memory effect stampé) donc ils
  clobbent ce slot du point de vue LLVM ⇒ aucune CSE fautive d'un
  `has_exception()` à travers un appel jetable. **Sain.**
- **`nofree`/`returns_noalias`/`allocsize` allocateurs** : conformes à la
  sémantique libc/arena ; `free`/`arena_reset`/`refcount_decrement` gardent
  `nofree=OFF` (`runtime_attrs.rs:194-318`), verrouillé par les tests
  (`freeing_helpers_omit_nofree`, `free_does_not_carry_nofree`). **Sain.**
- **`noundef` universel** (`nullness.rs:49-51`) : sain tant qu'Axle n'expose pas
  de valeur partiellement initialisée ; l'invariant est documenté et
  explicitement délégué à la décision sema (`nullness.rs:16-25`). **Sain**, mais
  c'est le point à re-tester en priorité si une feature `uninit` arrive.

---

## Annexe — drifts de doc (CONV-035, hors-perf mais relevés)

1. **`declare.rs:116-121`** : le commentaire de `apply_purity_attrs` affirme que
   le pré-pass « only carries entries that classify as `MemoryEffect::None`
   today ». **Périmé** : `purity::classify_function` produit aussi `ReadOnly`
   (`purity.rs:59-62`) et `declare.rs:148` émet `memory(read)` en conséquence.
   À corriger pour ne pas induire en erreur un futur lecteur (le mentionner pèse
   sur F6 : `ReadOnly` *est* déjà exploité).
2. **`runtime_attrs.rs:8-11`** : le `//!` dit que `memory(...)` est omis « because
   inkwell 0.9 has no builder for it ». **Périmé** : `apply_set`
   (`runtime_attrs.rs:424-430`) appelle bien `add_fn_memory_effect` pour le flag
   `readonly`. Idem `RuntimeAttrSet.readonly` doc (`runtime_attrs.rs:71-76`).

---

## Synthèse priorisée

1. **F1 `dereferenceable(N)` (P1)** — le gain le plus net et le plus sûr :
   API déjà présente (`add_param_dereferenceable`, dead-code), fait porteur
   = `nonnull` déjà stampé + `size_of(T)` accessible via `type_mapper`.
   Débloque le hoist de loads (LICM) sur toute boucle déréférençant un param.
2. **F2 `readonly` param (P1)** — `OwnershipKind::Borrowed` est déjà en main
   dans `param_abi_attrs::run` ; ajoute un 4ᵉ booléen à `ParamAbiAttrs` + un
   applier. Débloque CSE/hoist de loads autour des appels (no-clobber).
3. **F3 `nocapture` param (P1)** — même fait porteur (borrow non-capturé,
   *à confirmer*) ; le plus fort pour l'alias-analysis du caller (SROA/mem2reg
   d'allocas passées par adresse). Conditionné à la règle de capture du borrow.
4. **F4 `align N` (P2)** + **F5 `nonnull` retour (P2)** — petits ajouts,
   `is_nonnull_pointer` réutilisé en position retour, datalayout pour l'align ;
   vectorisation alignée + suppression de null-checks au site d'appel.
5. **F6 `memory(argmem:…)` (P2)** — raffinement de purity (le packer LLVM est
   déjà prêt, `api.rs:106-107`) : mod/ref plus fin pour les helpers purs.
6. **F7-F10 (P3)** — retour `noalias`/`deref` (sous preuve d'alloc fraîche),
   `hot`, `writeonly`, `mustprogress` dissocié : valeur réelle mais plus locale,
   ou dépendant d'une nouvelle surface (annotation/analyse).

> **Règle d'or respectée** : chaque attribut proposé est adossé à un fait
> stampable en sema (ownership keyword, `is_nonnull_pointer`, layout, purity).
> Les deux propositions à risque (`noalias` retour move-through, `nocapture`
> borrow) sont marquées *à confirmer* et ne doivent pas être émises sans la
> preuve sema correspondante — un attribut non prouvé = UB.
