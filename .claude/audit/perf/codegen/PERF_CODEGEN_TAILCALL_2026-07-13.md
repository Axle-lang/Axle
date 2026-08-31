# Perf codegen — Marquage `tail` / `musttail` en position terminale

**Date:** 2026-07-13
**Lens:** perf — les appels en position terminale sont-ils marqués `tail` /
`musttail` (TRE exprimé jusqu'au backend), et le sont-ils sur tous les chemins
d'appel

Audit lecture seule. Périmètre : `expr/calls.rs` (émission d'appel direct +
indirect), le stamp sema `effect.tail_position`
(`crates/0-base/axle_hir/src/expr/call_effect.rs:57`, posé par
`axle_sema/src/hir_analyses/call_effects.rs:55`, alimenté par
`hir_analyses/tail_call.rs` et ordonnancé `hir_analyses/schedule.rs:131`), la
convention d'appel (`optimization/attrs/call_conv.rs`), et le spec de passes
(`config.rs:192`).
Cross-ref sprint-11 `PERF_HIR_INLINE_TRE` (la boucle self-tail côté HIR). Sites
dont le gain dépend d'un bench : **(à confirmer)**.

---

## Résumé

Le chemin d'appel **direct** lit correctement le fait sema : quand
`effect.tail_position == Tail` (`calls.rs:183`), `calls.rs:184` pose
`site.set_tail_call(true)`
— CONV-001 respecté (le fait est stampé par `hir_analyses::call_effects`, codegen
le lit, il ne le re-dérive pas). La récursion terminale *directe sur soi-même*
est par ailleurs déjà transformée en **boucle** par la passe HIR `self_tail_call`
(cf. sprint-11), donc le cas le plus courant ne dépend pas du backend.

Trois limites subsistent, toutes du côté **application du stamp**, pas de
l'analyse :

1. Les appels **indirects** (closures / valeurs de fonction) ne sont jamais
   marqués `tail`, même en position terminale.
2. Le marqueur est `tail`, jamais `musttail` : c'est un *permis*, pas une
   garantie — sans `musttail` ni `-tailcallopt`, seuls les *sibling calls*
   (signature identique) sont réellement élidés.
3. Le spec des niveaux sous `-O2` ne contient pas `tailcallelim` (passe
   middle-end), donc un tail call non-sibling garde son cadre à `-O0` / `-O1`.

Conséquence pratique : la **récursion mutuelle terminale** (ou tout tail call
non-sibling, ou via valeur de fonction) **fait toujours croître la pile** et peut
déborder — le seul TRE garanti est la self-récursion directe (via la boucle HIR)
et les sibling calls de signature identique.

---

## Findings

### [S2] — Récursion mutuelle / tail call non-sibling : `tail` sans `musttail` ne garantit rien
**`expr/calls.rs:178-184`**

`set_tail_call(true)` pose le qualifieur LLVM `tail`, qui **autorise** mais
n'**oblige pas** l'élimination. Avec la convention `ccc` (défaut) et sans
`-tailcallopt`, LLVM n'élide que les *sibling calls* : même prototype, mêmes
types, pile qui ne croît pas. Un tail call vers une fonction de signature
différente (récursion mutuelle `f`→`g`→`f` avec arités distinctes) garde son
cadre. Le commentaire (`calls.rs:178-182`) le reconnaît : « the strict `musttail`
form is left for a later pass that can verify ABI match » — c'est la seule
occurrence du mot `musttail` dans tout `crates/3-codegen/`.

- **Problème.** Un programme s'appuyant sur la TRE de récursion mutuelle
  (interpréteur CPS, automate état→état) déborde la pile sur entrée profonde —
  correction *et* perf : le cadre par appel est un coût mémoire + un `push`/`pop`
  par niveau.
- **Pourquoi.** `musttail` (+ ABI identique) force l'élision au *jump* à tout
  niveau `-O` ; c'est la seule forme qui garantit un TRE sans croissance de pile.
- **Correction (côté sema + application).** Le fait `tail_position` est déjà
  stampé ; il faut un fait complémentaire « ABI compatible pour musttail »
  (mêmes types de retour/arguments, même convention) qu'une analyse sema peut
  établir, puis `site.set_tail_call` en mode `musttail` (ou basculer les callees
  internes `fastcc` + activer `tailcallopt` via `PassBuilderOptions`). La passe
  HIR `self_tail_call` couvre déjà la self-récursion ; ce finding vise la
  récursion **mutuelle** qu'elle ne peut pas transformer en boucle. Note :
  `fastcc` n'est pas à activer, il l'est déjà (voir [S4] plus bas) — ce qui
  manque est `tailcallopt` sur la `TargetMachine`, ou `musttail`.
- **Réf.** `expr/calls.rs:178-184` ; `hir_analyses/call_effects.rs:55` (stamp) ;
  `optimization/attrs/call_conv.rs:40-51` ; `config.rs:192` (pas de
  `tailcallelim`, pas de `tailcallopt`).

### [S2] — Les appels indirects ne sont jamais marqués `tail`
**`expr/calls.rs:107-155`**

`lower_indirect_call` (valeurs de fonction / closures, `:107`) reçoit bien
`effect: &CallEffect` (`:112`) mais ne s'en sert que pour
`args::ArgProofs::Stamped` (`:145`) et `emit_post_call_unwind_check` (`:153`) :
le site est bâti par `call_through` (`:146-148`) et **ne consulte jamais**
`tail_position` — aucun `set_tail_call`, contrairement au chemin direct
(`:184`). Les deux seules mentions de `tail_position` / `set_tail_call` du crate
codegen sont `calls.rs:183` et `:184`. Un appel de closure en position terminale
garde donc toujours son cadre.

- **Problème.** Le code idiomatique à ordre supérieur (callbacks, dispatch par
  table de fonctions en tail position) ne bénéficie d'aucune élision, même
  sibling. Asymétrie pure avec l'appel direct.
- **Pourquoi.** Le fait `tail_position` est déjà porté par le nœud `Call`,
  indépendamment de la cible directe/indirecte ; le chemin indirect l'ignore
  simplement.
- **Correction.** Lire le même `effect.tail_position` sur le chemin indirect et
  poser `set_tail_call(true)` sur le `call_indirect` site — aucun fait neuf, pure
  parité d'application. (Le `tail` sur appel indirect reste un permis, donc à
  coupler idéalement avec [S2-1] pour la garantie.)
- **Réf.** `expr/calls.rs:107-155` (chemin indirect) vs `:158-184` (chemin
  direct).

### [S3] — Sous `-O2`, `tailcallelim` absent : seuls les sibling calls sont élidés
**`config.rs:192`**

Le spec partagé par `-O0` et `-O1`
(`always-inline,mem2reg,sroa,early-cse,simplifycfg`) ne contient pas
`tailcallelim`. L'élimination middle-end des tail calls non-sibling ne tourne
qu'à `-O2+` (`default<O…>`). Le backend SelectionDAG honore quand même `tail`
pour les sibling calls, donc le marquage n'est pas inerte — mais un tail call
non-sibling sous `-O2` garde son cadre jusqu'à ce que `[S2-1]` (musttail) force
l'élision indépendamment du niveau.

- **Problème.** Écart de comportement TRE entre `-O0`/`-O1` (sibling seulement)
  et `-O2+` (tailcallelim). Un test qui passe à `-O2` peut déborder à `-O1`.
- **Correction.** `musttail` ([S2-1]) rend le TRE indépendant du niveau et
  supprime l'écart ; sinon, ajouter `tailcallelim` au spec de canonicalisation
  couvre les non-sibling au prix d'une passe de plus.
- **Réf.** `config.rs:185-192`.

### [S4] — `tail` lu du stamp, `fastcc` déjà appliqué (à préserver)
**`expr/calls.rs:178-184` ; `optimization/attrs/call_conv.rs:40-53`**

Le commentaire insiste : « Read off the call node's sema-stamped `effect`
(CONV-001), not the program-level set ». C'est le bon patron — noté pour écarter
toute « simplification » qui re-dériverait la position terminale dans codegen (ce
serait une violation CONV-001).

`fastcc` n'est pas un levier à câbler : il l'est. `is_fastcc_eligible`
(`call_conv.rs:40`, critères `:47-51` : `internal_linkage_default` ∧ non-native ∧
non-point-d'entrée ∧ `HirFunctionKind::Free` ∧ adresse non prise) pose
`LLVM_CALLCONV_FAST` symétriquement sur la déclaration (`apply_to_decl`, `:53`)
et sur le site d'appel (`expr/calls.rs:192`). Ctors, dtors, méthodes et méthodes
statiques restent en `ccc`. Ce qui manque à [S2-1] n'est donc que
`tailcallopt` sur la `TargetMachine`.

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Fait sema |
|---|---|---|---|---|---|
| 1 | S2 (L, correction+perf) | `calls.rs:178-184` | `tail` sans `musttail` → seuls sibling calls élidés ; récursion mutuelle déborde | fait « ABI-compatible musttail » + `set_tail_call` musttail, ou `tailcallopt` sur la machine (fastcc est déjà posé) | à créer (compat ABI) |
| 2 | S2 (M) | `calls.rs:107-155` | appels indirects jamais marqués `tail` | lire `effect.tail_position` sur le chemin indirect | aucun (stamp existe) |
| 3 | S3 (M) | `config.rs:192` | spec sous `-O2` sans `tailcallelim` : écart TRE vs `-O2+` | musttail (#1) ou ajouter `tailcallelim` au spec | — |
| 4 | S4 (—) | `calls.rs:178-184`, `call_conv.rs:40-53` | stamp lu sans re-dérivation ; `fastcc` déjà posé | rien (à préserver, CONV-001) | — |

**Verdict.** L'ossature est correcte et CONV-propre : le stamp `tail_position`
est lu, et la self-récursion est déjà une boucle côté HIR (`self_tail_call`). Les
gaps sont tous du côté **application** : [S2-2] (appels indirects non marqués)
est un fix trivial et sans fait neuf — pure parité avec l'appel direct ; [S2-1]
(absence de `musttail`) est le vrai enjeu correction+perf pour la récursion
**mutuelle** terminale, qui déborde aujourd'hui la pile faute de garantie
d'élision. Attaquer [S2-2] d'abord (gratuit), puis [S2-1] qui requiert une
analyse de compatibilité ABI ; [S3] disparaît avec `musttail`.
