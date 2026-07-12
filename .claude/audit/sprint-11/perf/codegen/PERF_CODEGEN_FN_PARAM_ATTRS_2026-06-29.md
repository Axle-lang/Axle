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
`memory(...)` typé LLVM 18, `noalias`/`nonnull`/`noundef`/`dereferenceable`/
`align` param, `nounwind`/`willreturn`/`mustprogress`/`cold` fn, `nonnull`/
`noundef`/`noalias` en position retour). Les deux manques restants dépendent
d'une **surface source ou d'une analyse qui n'existe pas encore** : un attribut
`hot` (symétrique de `cold`) sans annotation `@hot` ni profil, et `writeonly`
sur out-params sans analyse de mutation par paramètre.

| Prio | Finding | Attribut manquant | Fait sema porteur |
|---|---|---|---|
| **P3** | F8 | `hot` (pas de `@hot`/`hot_functions`) | annotation source absente |
| **P3** | F9 | `writeonly` sur out-params | pas de champ `ParamAbiAttrs` ni d'analyse mutation |

**Soundness des attributs actuellement émis :** aucun attribut clairement
unsound détecté (voir §Soundness).

---

## Findings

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
  sur la ligne icache chaude). À traiter avec le système d'annotations.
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

## Synthèse priorisée

1. **F8 `hot` (P3)** — dépend d'une nouvelle surface : annotation source `@hot`
   (symétrique de `@cold`) ou profil PGO. Sans elle, aucun fait porteur ⇒ rien
   à émettre.
2. **F9 `writeonly` (P3)** — dépend d'une analyse de mutation par paramètre.
   `OwnershipKind::Mutable` ne distingue pas out de in-out ; sans preuve
   « écrit mais jamais lu avant écriture », `writeonly` serait un miscompile.

> **Règle d'or** : un attribut est adossé à un fait *effectivement appliqué* en
> sema, pas à un fait *documenté*. Un attribut posé sur une propriété
> aspirationnelle (non prouvée par une analyse) est un miscompile.
