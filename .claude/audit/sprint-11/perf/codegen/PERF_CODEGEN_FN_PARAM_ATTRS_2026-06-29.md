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
| **P1 ⚠ UNSOUND** | F2 | `readonly` sur params `borrow<T>` | ~~`OwnershipKind::Borrowed`~~ — **insuffisant, voir note** |
| **P1 ⚠** | F3 | `nocapture` sur params `borrow<T>` | escape (E0513) — sûr pour les *escapable-ref*, PAS pour `Array`/`Function`/… |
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

> **Résolus (retirés de ce fichier).**
> - **F1 `dereferenceable(N)` param** — implémenté (`param_attrs::dereferenceable`) :
>   `dereferenceable(size_of(pointee))` stampé sur les params `own`/`shared`/
>   `borrow`/`arenaref<Class>` non-null (pointee = classe sizée résolue via
>   `resolve_struct_type` + le nouvel oracle kernel `AbiLayout`). `weak<T>`
>   **exclu** (payload potentiellement libéré ⇒ non-déréférençable), primitifs/
>   `String`/`Array` skippés (`peel_class_id → None`). Vérifié en IR
>   (`dereferenceable(8)` sur un `Box` param + le `this` du ctor).
> - **F5 `nonnull` retour** — implémenté (`return_attrs`) : `nonnull` + `noundef`
>   en position retour quand `is_nonnull_pointer(effective_return_type)`.
> - **F4 `align N` param** — implémenté à côté de `dereferenceable` dans
>   `param_attrs::dereferenceable` : `align align_of(pointee)` (via
>   `AbiLayout::abi_alignment`, gardé `> 1`) sur les mêmes params classe non-null.
>   Vérifié en IR (`align 4 dereferenceable(8)` sur un `Box` param).
>
> ⚠️ **F2 `readonly` / F3 `nocapture` — NON implémentés, réévalués UNSOUND en
> l'état.** Le fait porteur supposé (`Borrowed` = lecture seule / n'échappe pas)
> est **aspirationnel, pas appliqué** : (1) `self` est toujours `Borrowed` mais
> une méthode mute `this.field` (écriture *à travers* le pointeur self) ;
> (2) un param `Borrowed` classe/struct est librement mutable —
> `fn f(p : Point) { p.x = 5 }` est **accepté** (sema pose tout param `Mutable`,
> aucun check ne rejette l'écriture). Donc `readonly` sur un `Borrowed` écrit =
> **miscompile**. `readonly` correct exige une analyse « writes-through »
> dédiée (remonter chaque lvalue d'écriture Field/Index/Deref jusqu'à la racine
> param). `nocapture` n'est sûr que pour les formes *escapable-ref* que E0513
> traque (exclure `Array`/`Function`/`Task`/`Future`/`Ptr`). Les deux passent
> en **backlog feature-scale**, pas en projection simple.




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

## Annexe — drifts de doc (CONV-035) — **résolus**

Les deux commentaires périmés relevés ici (`declare.rs` `apply_purity_attrs`
prétendant que la purity ne porte que `MemoryEffect::None` / `readnone`, et le
`//!` + doc de champ de `runtime_attrs.rs` prétendant que `memory(...)` est omis
faute de builder inkwell) ont été **corrigés** : les docs décrivent désormais le
`add_fn_memory_effect` typé LLVM 18 réellement émis.

---

## Synthèse priorisée

> **Implémentés : F1 `dereferenceable(N)`, F4 `align N`, F5 `nonnull` retour**
> (voir la note en tête de §Findings). Restent ci-dessous les manques ouverts.

1. **F2 `readonly` / F3 `nocapture` (P1) — feature-scale, requièrent une
   analyse dédiée.** `Borrowed` n'implique NI immutabilité (self + params
   classe mutent à travers le pointeur) NI non-capture universelle. `readonly`
   exige une analyse « writes-through » ; `nocapture` doit se restreindre aux
   formes *escapable-ref* (E0513). À ne PAS émettre en projection naïve = UB.
2. **F6 `memory(argmem:…)` (P2)** — raffinement de purity (le packer LLVM est
   déjà prêt, `api.rs:106-107`) : mod/ref plus fin pour les helpers purs.
3. **F7-F10 (P3)** — retour `noalias`/`deref` (sous preuve d'alloc fraîche),
   `hot`, `writeonly`, `mustprogress` dissocié : valeur réelle mais plus locale,
   ou dépendant d'une nouvelle surface (annotation/analyse).

> **Règle d'or (renforcée par F2/F3)** : un attribut est adossé à un fait
> *effectivement appliqué* en sema, pas à un fait *documenté*. Le doc
> `OwnershipKind::Borrowed = "read-only"` est aspirationnel ; l'émettre en
> `readonly` LLVM sans preuve « n'écrit pas à travers » est un miscompile.
