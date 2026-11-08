# Refonte `sema` / `codegen` — moteur d'annotations unifié (`axle_attr`)

> **Conception** : 26 juin 2026 · **Statut vérifié le 9 août 2026 : rien n'est construit.**
> Pas de crate `axle_attr`, pas d'`AttrRegistry` ni d'`AttrSet`, `@link_name` est toujours
> reconnu par comparaison de chaîne (`hir_builder/function/mod.rs`), `VectorizeHint`
> traverse toujours dix-neuf fichiers, et ni `HirField` ni `HirTypeDef::Class` ne portent
> de liste d'attributs. La campagne n'est pas non plus inscrite au ledger vivant
> `.claude/roadmap/README.md` : elle n'a jamais été prise.
>
> **Premier socle posé le 27 septembre 2026.** Le moteur de résolution existe,
> sous une autre forme que `axle_attr` : `axle_sema_kernel::annotation` (L0 —
> `Registry` de `Spec`s, `resolve` qui rend en une passe les valeurs et les refus
> typés) et, côté politique, `axle_sema::hir_builder::annotation` (la table des
> sept annotations, les `Site`s, la vérification `passes::annotation_check`, la
> lecture `annotation::read`). Il ferme I-1, I-2 et I-4 du rapport 01. Rien n'est
> encore porté sur le HIR (`AttrSet`), `@vectorize` / `@unroll` restent hors du
> moteur, et `@target` / `@upsert` / `@derive` y sont en forme `Free`. Voir
> `.claude/docs/overview/kernels/annotations.md`.
>
> **Mandat d'origine** : consolidation, aucune feature de langage, iso-sémantique.

---

## La thèse, inchangée

Il existe trois mécanismes disjoints pour transporter un même concept — *un fait nommé
attaché à une déclaration* :

- **(A) les annotations de surface** : `@derive` désucré au parse-time depuis une table
  (le bon motif), `@link_name` reconnu par un littéral en sema, `@vectorize`/`@unroll`
  portés par un enum recopié couche par couche, et tout autre nom silencieusement perdu.
- **(B) les faits compilateur** : une quarantaine de champs sur `HirFunction`, stampés
  par autant de passes d'analyse, chacun câblé à la main de bout en bout.
- **(C) les annotations de champ / de classe** : inexistantes — rien ne les stocke, donc
  aucun ORM ni aucune réflexion n'est exprimable.

Aucune de ces colonnes ne partage une ligne de code avec les autres : ni type commun
« annotation résolue », ni registre qui sache où un nom s'applique, quels arguments il
accepte, qui le traite. Faute de ce socle, chaque annotation a inventé son chemin.

Cette thèse tient toujours. Ce qui a changé, c'est le terrain sur lequel elle s'appliquerait.

## Ce que l'arbre a acquis depuis, et qui change le plan

Quatre mécanismes sont arrivés entre-temps. Aucun n'est le moteur d'annotations, mais
chacun en occupe une part — le plan doit s'y raccorder au lieu de les doubler.

- **L'ordonnancement est devenu une donnée.** Les analyses ont leur table
  (`hir_analyses/schedule.rs`) : chaque ligne déclare son label, ses `requires`, son point
  d'entrée, et le bit `analyses_run` que son `on_ran` bascule. Le bookkeeping recopié à la
  main que le rapport 05 §4 visait n'existe plus — il a été fermé par cette route, pas par
  le registre d'attributs. Même chose côté checks bloquants
  (`hir_builder/pipeline/checks_schedule.rs`), exécutés par le scheduler L0
  `axle_sema_kernel::pass::Pipeline`. **Le registre d'attributs ne doit pas re-proposer un
  ordonnanceur** : il en existe un, générique et testé.
- **Les faits se regroupent.** `axle_hir::verdict::{abi, array, async_result, call, class,
  ctor, div, escape, range, vector}` rassemble des faits qui étaient des champs épars. C'est un pas
  vers « un sac de faits par nœud » sans en être un — le plan doit dire s'il absorbe ces
  modules ou s'appuie dessus.
- **La provenance existe.** `axle_hir::Stamped<T>` porte `{ value, by: PassId, why: Reason }`
  — précisément le « qui a décidé ça, et pourquoi » qu'un `AttrSet` de faits compilateur
  devrait offrir. À réutiliser, pas à réinventer.
- **Codegen a une porte unique sur le HIR.** `hir_codegen/read/`, gardée par
  `axle_internal_lint` `hir-read-outside-reading-surface`, est le seul endroit d'où codegen lit le HIR. Le
  `codegen::attr_emit` prévu par le rapport 02 est un habitant naturel de cette porte, pas
  une seconde.

## Les rapports

| # | Fichier | Objet | Statut |
|---|---|---|---|
| 01 | [`01-etat-actuel.md`](01-etat-actuel.md) | l'inventaire des trois mécanismes | re-vérifié le 2026-08-09 |
| 02 | [`02-architecture.md`](02-architecture.md) | l'architecture cible (`axle_attr` L1, registre, handlers) | conception, non construite |
| 03 | [`03-arbre-appel.md`](03-arbre-appel.md) | l'arbre d'appel `resolve → validate → stamp → reflect → emit` | conception, non construite |
| 04 | [`04-reflexion.md`](04-reflexion.md) | la réflexion compile-time et la table runtime opt-in | conception, non construite |
| 05 | [`05-doublons.md`](05-doublons.md) | les doublons à éliminer | re-vérifié ; §4 retiré (fermé autrement) |
| 06 | [`06-migration.md`](06-migration.md) | la migration en phases compilables | conception, non construite |

Ordre de lecture : **cette page → 01 → 02 → 04 → 03 → 05 → 06**.

## Les invariants, si la refonte est reprise

1. **Iso-sémantique.** Aucun `compile_pass` / `compile_fail` ne change de couleur, aucun
   code `E0xxx` ne bouge, `tests/invariants.rs` reste vert (CONV-034).
2. **Le contrat fondateur est renforcé, pas contourné.** Toute reconnaissance, validation et
   décision vit en sema ; codegen lit l'`AttrSet` résolu à travers `read/`.
3. **Frontières de couche.** `axle_attr` serait L1 pur (donnée, `#![forbid(unsafe_code)]`),
   le registre et les handlers L2, l'émission L3. Aucune dépendance montante (`check_layers.sh`).
4. **Zéro coût par défaut.** Aucune table runtime, aucun octet de métadonnée tant qu'un site
   de réflexion dynamique réel n'existe pas — et un watchdog pour le garantir, avec ses deux
   fixtures, sinon le gate ne compte pas.
5. **Migration additive.** Chaque étape laisse l'arbre compilable et les watchdogs verts ;
   les faits compilateur migrent un à la fois, en dernier.
6. **Un nom inconnu du registre reste non bloquant** — le comportement actuel, formalisé au
   lieu d'être un abandon silencieux.

## La question qui précède la reprise

La surface utilisateur (réflexion `std::reflect`, `@Entity`, ORM) est **conçue** au rapport
04 mais explicitement hors du mandat de consolidation. Reprendre le sprint sans trancher
d'abord cette question revient à construire un moteur pour un seul passager : les quatre
annotations existantes marchent aujourd'hui, mal mais elles marchent. Ce qui justifie le
moteur, c'est ce qu'il **débloque** — et cela, c'est une décision de langage, pas de
consolidation.
