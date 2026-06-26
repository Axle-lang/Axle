# Refonte `sema` / `codegen` — moteur d'annotations unifié (`axle_attr`)

> **Date** : 26 juin 2026
> **Sprint** : sprint-10 (suite directe du sprint-09 « kernel constructeur de langage »)
> **Périmètre** : `crates/axle_ast`, `crates/axle_hir`, `crates/axle_sema`, `crates/axle_codegen`, `crates/axle_common`, `crates/axle_lsp` ; lecture intégrale ciblée + `grep`, chaque finding est sourcé `fichier:ligne`.
> **Mandat** : **consolidation de l'existant. Aucune feature de langage.** Iso-sémantique — tests verts, programmes Axle valides compilent à l'identique, programmes volontairement défectueux restent `result.is_failed` au même code `E0xxx`.
> **Thèse** : il existe aujourd'hui **trois mécanismes disjoints** pour transporter un même concept — *« un fait nommé attaché à une déclaration »*. Les unifier dans **un seul moteur d'annotations** (un crate L1 de données `axle_attr` + un *registry* sema piloté par table + un fichier par annotation) supprime la dette répartie, débloque la **réflexion compile-time à coût nul**, et rend l'ajout d'une annotation (utilisateur **ou** compilateur) *un changement à un seul endroit*.

---

## 0. Le moteur, en une image

```
  AVANT — trois grammaires pour « un fait nommé sur une déclaration »
  ┌──────────────────────────────────────────────────────────────────────────────────┐
  │ (A) annotations surface  @derive @link_name @vectorize @unroll                    │
  │      → @derive  : desugar AST au PARSE-TIME (table DERIVABLES — le seul bon motif)│
  │      → @link_name : string-match `a.name != "link_name"` en SEMA (function/mod.rs)│
  │      → @vectorize/@unroll : enum VectorizeHint copié AST→HIR→codegen (16 fichiers)│
  │      → tout autre nom : SILENCIEUSEMENT ABANDONNÉ (docs: "carried through")       │
  │ (B) faits compilateur     inline cold purity termination fp_mode intrinsic …      │
  │      → 26 passes hir_analyses → 45 champs HARDCODÉS sur HirFunction               │
  │      → suivis par AnalysesRun { 25 bool } + assert_analyses_ran (N endroits)      │
  │ (C) annotations de champ/classe   @Entity @Column …                              │
  │      → AUCUN stockage : HirField / HirTypeDef::Class n'ont pas de liste d'attrs   │
  │      → ORM / réflexion : IMPOSSIBLE à exprimer                                    │
  └──────────────────────────────────────────────────────────────────────────────────┘

  APRÈS — un moteur, une donnée, un registre, un fichier par annotation
  ┌──────────────────────────────────────────────────────────────────────────────────┐
  │  [L1] axle_attr        DONNÉE PURE, agnostique d'Axle                             │
  │       AttrId · Attr · AttrSet · AttrTarget · AttrArg · AttrSchema · AttrError     │
  │       (le « sac d'attributs » typé porté par chaque nœud HIR annotable)           │
  │                         ▲ «use»                                                   │
  │  [L2] axle_sema::attr   POLITIQUE : le registre + un handler par annotation       │
  │       AttrRegistry (table SSOT nom→schéma+handler)                                │
  │       AttrResolver  (1 passe : AST.annotations → AttrSet validés sur le HIR)      │
  │       handlers/{inline,cold,link_name,vectorize,unroll,derive,fp_mode,intrinsic}  │
  │       reflect/ (requêtes compile-time : fields_of, methods_of, attrs_of)          │
  │                         ▲ «read»                                                  │
  │  [L3] axle_codegen::attr_emit                                                     │
  │       lit l'AttrSet stampé (jamais le HIR brut) → attributs LLVM / métadonnées    │
  │       reflect_table (table statique opt-in, clé = slot __type_id existant)        │
  └──────────────────────────────────────────────────────────────────────────────────┘
```

> **Contrat fondateur préservé** : *sema décide, codegen transcrit* (CONV-001…004).
> Le moteur ne l'enfreint pas — il le **renforce** : toute reconnaissance d'annotation,
> toute validation, toute décision de stamping vit en sema ; codegen lit l'`AttrSet` résolu.

---

## 1. État d'entrée — ce qui est DÉJÀ sain (pour ne pas auditer dans le vide)

```
  Watchdogs CI (27)  ..................................... tous verts sur HEAD
  Fichiers de production > 450 lignes  ................... 0 (CONV-017 respecté)
  .unwrap() / panic! en production  ...................... 0 (CONV-021…023)
  Centralisation des messages d'erreur  ................. forte (axle_codegen::error::msg::*, SemanticError::*)
  Constantes ABI / labels / seuils  ..................... centralisées (axle_common::abi::*, labels::*)
  Découpage thématique en fichiers  ..................... déjà profond (sema/hir_builder, codegen/hir_codegen)
  @derive  ............................................. DÉJÀ data-driven (table DERIVABLES) — le motif à généraliser
  Slot RTTI __type_id : i32  ........................... DÉJÀ présent (field 0 d'une classe) — clé de réflexion gratuite
  Ordre des champs déterministe  ....................... GARANTI (decl_types préserve l'ordre, phys_field_index décale)
```

Plusieurs exigences de la consigne sont **déjà satisfaites au niveau ligne-à-ligne**. La dette
est **architecturale et invisible aux watchdogs** : un même concept (« fait nommé ») réimplémenté
trois fois, à trois étages, sans aucune surface commune.

---

## 2. La cause racine, en une phrase

> Il n'existe pas de **modèle de donnée unique** pour « une annotation résolue », ni de **registre**
> qui sache, pour un nom donné, *où elle peut s'appliquer*, *quels arguments elle accepte*, *qui
> la traite*, et *si elle est lisible au runtime*. Faute de ce socle, chaque annotation a inventé
> son propre chemin (parse-time / sema string-match / enum dédié / champ HIR hardcodé), et les
> annotations que personne n'a câblées (champ, classe, utilisateur) **n'existent tout simplement pas**
> au-delà du parseur.

Quatre mesures, indépendantes, pointent vers cette cause :

| Symptôme | Mesure | Détail |
|---|---|---|
| Faits compilateur **hardcodés** | 45 + 25 + 26 | 45 champs sur `HirFunction`, 25 bits `AnalysesRun`, 26 passes `hir_analyses` — un fait = N endroits |
| Annotations surface traitées **à 4 étages** | 4 | `@derive` (parse), `@link_name` (sema), `@vectorize` (enum), reste (jeté) |
| `VectorizeHint` **dispersé** | 16 fichiers | un seul concept de hint touche 16 fichiers AST/HIR/codegen/common |
| Annotations de champ/classe **inexistantes** | 0 | `HirField` / `HirTypeDef::Class` n'ont aucune liste d'attributs |

---

## 3. Les rapports de la refonte (jeu complet, autonome)

| # | Fichier | Objet |
|---|---|---|
| 00 | `00_INDEX_MOTEUR_ANNOTATIONS_2026-06-26.md` | ce document : cadrage, thèse, moteur, état d'entrée |
| 01 | `01_AUDIT_ANNOTATIONS_ETAT_ACTUEL_2026-06-26.md` | inventaire sourcé `fichier:ligne` des 3 mécanismes ; métriques ; états illégaux représentables |
| 02 | `02_ARCHITECTURE_MOTEUR_ANNOTATIONS_2026-06-26.md` | architecture cible : `axle_attr` (L1), registre, handlers, schémas ASCII avant/après, réorg dossiers, nommage, LSP |
| 03 | `03_PLAN_ALGORITHMIQUE_ARBRE_APPEL_2026-06-26.md` | arbre d'appel complet `resolve → validate → stamp → reflect → emit` ; une fonction par cas ; exhaustivité prouvée |
| 04 | `04_REFLECTION_COMPILE_RUNTIME_ZERO_COUT_2026-06-26.md` | **dédié** : réflexion compile-time (fields/methods/attrs), table runtime opt-in clé `__type_id`, ORM, garantie zéro coût / zéro bloat |
| 05 | `05_CATALOGUE_DOUBLONS_HELPERS_CONSTANTES_2026-06-26.md` | doublons massifs → helpers nommés, classes porteuses d'état, centralisation constantes/erreurs (`attr_names.rs`, `attr_errors.rs`) |
| 06 | `06_PLAN_MIGRATION_INCREMENTALE_ISO_SEMANTIQUE_2026-06-26.md` | migration en étapes compilables, invariants à ne jamais casser, tests à préserver, nouveaux watchdogs |

**Ordre de lecture** : **00 → 01 → 02 → 04 → 03 → 05 → 06**
(le 04 détaille la réflexion, pilier introduit au 02 ; le 03 outille le 02+04 ; le 06 séquence le tout).

---

## 4. Comment la refonte répond à la consigne

| Consigne | Réponse | Rapport |
|---|---|---|
| Moteur d'annotation statique **et** dynamique, compile-time **et** runtime | `AttrSet` résolu (compile-time) + table opt-in clé `__type_id` (runtime) | 02, 04 |
| Mêmes features que TypeScript / Java | annoter fn/classe/champ/méthode/param, lire au runtime, itérer fields, voir quel field a quel attribut | 02, 04 |
| Sans coût perf, sans alourdir le binaire, pas de table de layout sauf si nécessaire | tout résolu compile-time (GEP directs) ; table runtime émise **seulement** sur usage réel + watchdog | 04 |
| Réflexion à la Java pour ORM, sans overhead | surface `std::reflect::getFields<T>()` / `fieldsOf(obj)` (importée, déroulée compile-time) ; vues internes `reflect::fields_of/methods_of/attrs_of` ; `f.get`/`f.set` → GEP direct | 04 |
| Le moteur héberge les annotations **built-in** ; tout passe par le même mécanisme | built-ins enregistrés via la **même API** que l'utilisateur (table `BUILTIN_ATTRS`) | 02, 03 |
| API compilateur propre pour créer des annotations + traiter le HIR en sema | trait `AttrHandler { validate, stamp, reflect }` + `AttrRegistry::register` | 02, 03 |
| Plus de termes hardcodés ; manager ; un fichier par annotation | `attr_names.rs` (SSOT noms), `AttrRegistry` (manager), `handlers/<nom>.rs` (1 fichier) | 02, 05 |
| Compatibilité maximale LSP / vscode | `AttrSchema` exposé au LSP : complétion, hover, diagnostics, sémantique-tokens des `@…` | 02 |
| Aucune merde mémoire / pointeurs | `axle_attr` est `#![forbid(unsafe_code)]`, pure donnée ; aucune nouvelle allocation runtime par défaut | 02, 04 |
| Split correct, fichiers courts, sous-dossiers thématiques | `attr/{registry,resolve,handlers/,reflect/}` ; chaque handler < 120 L | 02, 05 |
| Détecter doublons → helpers ; classes porteuses d'état ; appels chaînés | `AttrResolver` porte l'état ; helpers `attr_set.has/get/require` ; catalogue sourcé | 05 |
| Optimiser le HIR avant LLVM plus facilement | une passe d'optim devient *un handler enregistré* ; ordre vérifié par le registre | 02, 03 |
| Pas de feature ; conserver tests verts + `result.is_failed` | migration iso-sémantique, built-ins routés sans changement de comportement | 06 |

> **Frontière feature / consolidation (lue explicitement)** : la refonte **livrée** est une
> *consolidation* — le moteur + le re-routage iso-sémantique des annotations existantes
> (`@link_name`, `@vectorize`, `@unroll`, `@derive`) et des faits compilateur. La **surface
> utilisateur** de réflexion (module `std::reflect` : `getFields<T>()`, `fieldsOf(obj)` sur `dyn`,
> `@Entity`…) est **conçue** (rapport 04) de sorte
> qu'elle devienne une *addition feuille* (un handler + un builtin) — elle n'est pas activée
> dans ce sprint, conformément à « pas de feature cette fois ».

---

## 5. Invariants de la refonte (à ne jamais casser)

1. **Iso-sémantique.** Aucun `compile_pass` / `compile_fail` ne change de couleur ; aucun code
   `E0xxx` ne change. `crates/axle_sema/tests/invariants.rs` reste vert (CONV-034).
2. **Contrat fondateur.** *sema décide, codegen transcrit.* Le moteur le renforce ; `codegen::attr_emit`
   lit l'`AttrSet`, jamais l'AST ni la forme HIR brute.
3. **Frontières de couche.** `axle_attr` est L1 pur (dépend de `axle_common` + `axle_diagnostics`
   seulement). Le registre + handlers sont L2 (`axle_sema`). L'émission est L3 (`axle_codegen`).
   Aucune dépendance montante (R-01…R-08, `tools/check_layers.sh`).
4. **Zéro coût par défaut.** Aucune table runtime, aucun octet de métadonnée n'est émis tant qu'un
   site de réflexion *dynamique* réel n'existe pas. Garanti par watchdog (`check_no_reflect_table_without_use.sh`).
5. **Migration incrémentale.** Chaque étape laisse l'arbre compilable et tous les watchdogs verts.
   Les faits compilateur (`AnalysesRun`) migrent **un à la fois** (le plus risqué — fait en dernier,
   rapport 06).
6. **Forwards-compat préservée.** Le comportement actuel « annotation déclarative inconnue =
   non bloquant » reste l'option par défaut pour les *noms inconnus du registre* (le moteur la
   formalise au lieu de l'abandonner silencieusement).

---

## 6. Glossaire du sprint

| Terme | Définition |
|---|---|
| **Annotation (surface)** | `@Name` / `@Name(args)` écrit par l'utilisateur au-dessus d'une déclaration ou d'une boucle. |
| **Attribut (résolu)** | `Attr` = une annotation validée par le registre : `AttrId` + arguments typés. Vit dans un `AttrSet`. |
| **Fait compilateur** | Décision interne stampée par une analyse (`inline`, `cold`, `purity`…). Aujourd'hui un champ HIR ; demain un attribut built-in du même moteur. |
| **`AttrSet`** | Le sac typé d'attributs porté par un nœud HIR annotable (fn / classe / champ / méthode / param / boucle). |
| **`AttrSchema`** | La déclaration d'une annotation : nom, cibles légales, schéma d'arguments, réflexion-runtime ? |
| **`AttrHandler`** | Le code d'une annotation : `validate` (sema), `stamp` (HIR→décision), `reflect` (réflexion). Un fichier par handler. |
| **Réflexion compile-time** | Requêtes `fields_of/methods_of/attrs_of` résolues entièrement par sema ; codegen émet des GEP directs. |
| **Réflexion runtime (opt-in)** | Table statique `const` indexée par `__type_id`, émise *uniquement* sur usage dynamique réel. |

---

*Fin du document 00. Suite : `01_AUDIT_ANNOTATIONS_ETAT_ACTUEL_2026-06-26.md`.*
