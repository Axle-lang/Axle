# 06 — Plan de migration incrémentale, iso-sémantique

> **Statut vérifié le 14 septembre 2026 : aucune phase n'a démarré.** Chaque
> colonne « AVANT » est le code actuel. Le lot de la phase 6 est plus étroit qu'écrit :
> l'ordonnancement que promettait cette phase est déjà payé par
> `hir_analyses/schedule.rs` ; ce qui reste est les *champs*. Et le diagnostic
> pilote de la phase 1, `malformed_link_name`, n'a **aucun échantillon**
> `compile_fail` — le snapshot qu'elle gèlerait est incomplet.


> **Date** : 26 juin 2026 · **Sprint** : sprint-10
> **Objet** : transformer l'architecture cible (rapports 02 / 03 / 04) en une **suite d'étapes compilables**, chacune laissant l'arbre vert et tous les watchdogs au vert. Aucune étape n'introduit de feature ; aucune ne change la couleur d'un test `compile_pass` / `compile_fail`, ni un code `E0xxx`. Les faits compilateur (`AnalysesRun`) — la migration la plus risquée — sont déplacés **un à la fois, en dernier**.

---

## Table des matières

1. Principe directeur : *additif d'abord, retrait prouvé ensuite*
2. Le corpus de tests à garder vert (chemins réels)
3. Vue d'ensemble : 7 phases, chacune compilable
4. Phase 0 — socle `axle_attr` (L1) sans consommateur
5. Phase 1 — registre + résolveur sema, **en double aveugle**
6. Phase 2 — bascule de `@link_name` (le plus simple)
7. Phase 3 — bascule de `@vectorize` / `@unroll`
8. Phase 4 — bascule de `@derive`
9. Phase 5 — `AttrSet` sur champ / classe (réflexion read-only)
10. Phase 6 — faits compilateur (`AnalysesRun`), un par un
11. Invariants à ne jamais casser (check-list par étape)
12. Nouveaux watchdogs et leur calendrier d'activation
13. Procédure de retrait d'un mécanisme legacy (gabarit)
14. Plan de repli (rollback) par phase

---

## 1. Principe directeur : additif d'abord, retrait prouvé ensuite

La règle unique qui rend chaque étape sûre :

```
  ┌──────────────────────────────────────────────────────────────────────────┐
  │  RÈGLE D'OR DE LA MIGRATION                                               │
  │                                                                          │
  │  1. AJOUTER le nouveau chemin À CÔTÉ de l'ancien (le HIR porte LES DEUX) │
  │  2. CALCULER les deux, comparer par debug_assert d'égalité               │
  │  3. BASCULER un seul lecteur (codegen) vers le nouveau chemin            │
  │  4. PROUVER l'égalité sur tout le corpus (compile_pass + fail + invariants)│
  │  5. RETIRER l'ancien champ SEULEMENT quand (4) tient sur tout le corpus  │
  └──────────────────────────────────────────────────────────────────────────┘
```

> Conséquence : **à aucun instant** le HIR n'est dans un état où la décision codegen
> dépend d'un champ qui n'existe pas encore, ou d'un champ déjà supprimé. La fenêtre de
> coexistence (étapes 1→2 ci-dessus) est explicitement *redondante* — c'est le prix de la sûreté.

Schéma de la fenêtre de coexistence, pour un fait `X` donné :

```
   AVANT bascule           PENDANT (coexistence)            APRÈS retrait
   ─────────────           ─────────────────────            ─────────────
   HirFn { x_legacy }      HirFn { x_legacy, attrs }        HirFn { attrs }
        │                       │         │                      │
        ▼                       ▼         ▼                      ▼
   codegen lit x_legacy    debug_assert(x_legacy            codegen lit
                              == attrs.get(X))                attrs.get(X)
                              │
                              └─ codegen lit attrs.get(X)  ← bascule du lecteur
                                 (x_legacy encore calculé,
                                  mais plus lu en prod)
```

Légende : `─►` flux de donnée ; `debug_assert` n'existe qu'en build de test (zéro coût release).

---

## 2. Le corpus de tests à garder vert (chemins réels)

Volumes recalculables : `find tests/samples/<corpus> -name '*.axle' | wc -l`.

| Corpus | Chemin réel | Volume | Rôle dans la migration |
|---|---|---|---|
| Échantillons qui **doivent compiler** | `tests/samples/compile_pass/` | ~1100 | aucun ne doit régresser en `is_failed` |
| Échantillons **volontairement défectueux** | `tests/samples/compile_fail/` | ~320 | chacun doit **rester** `result.is_failed` avec le **même** `E0xxx` |
| Features non encore livrées | `tests/samples/pending_features/` | ~14 | restent `pending` — le moteur ne les active pas |
| Invariants HIR sema | `crates/2-sema/axle_sema/tests/invariants.rs` | — | reste vert (CONV-034) |
| Invariants HIR donnée | `crates/0-base/axle_hir/src/program/invariants.rs` | — | étendu (nouveaux `debug_assert` d'égalité) |
| Harnesses par phase | `crates/{1-frontend/axle_lexer,1-frontend/axle_parser,2-sema/axle_sema,3-codegen/axle_codegen}/tests/samples.rs` + `axle_cli/tests/integration` | — | exécutés à chaque étape |

> **Garde-fou central** : un échantillon `compile_fail` qui passerait au vert est **plus grave**
> qu'un `compile_pass` qui casse — il signale une **perte de diagnostic**. La phase 1 introduit
> donc, *avant toute bascule*, un test qui **fige le code `E0xxx`** de chaque `compile_fail` lié à
> une annotation (`@link_name` mal formé, `@derive` sur cible illégale…).

```
  Snapshot des diagnostics — figé en Phase 1, vérifié à CHAQUE phase suivante
  ┌────────────────────────────────────────────────────────────────────────┐
  │  compile_fail/link_name_empty.ax        → attendu  E0xxx (inchangé)     │
  │  compile_fail/link_name_two_args.ax      → attendu  E0xxx (inchangé)     │
  │  compile_fail/derive_on_function.ax      → attendu  E0xxx (inchangé)     │
  │  compile_fail/vectorize_bad_target.ax    → attendu  E0xxx (inchangé)     │
  │  … (tout `compile_fail` touchant une annotation)                        │
  └────────────────────────────────────────────────────────────────────────┘
            │
            ▼  la bascule d'un handler ne PASSE que si le snapshot est identique
```

---

## 3. Vue d'ensemble : 7 phases, chacune compilable

```
  Phase 0  axle_attr (L1)            ── crate de donnée pure, 0 consommateur     ░ sûr
     │                                  (forbid unsafe ; ne change aucun comportement)
     ▼
  Phase 1  registre + résolveur      ── sema calcule AttrSet EN DOUBLE,           ░ sûr
     │     (double aveugle)             codegen lit toujours le legacy
     ▼                                  + snapshot des E0xxx figé
  Phase 2  @link_name                 ── 1 champ, 1 lecteur → bascule pilote     ▒ faible
     │
     ▼
  Phase 3  @vectorize / @unroll       ── enum VectorizeHint → AttrSet (17→2 fich.)▒ moyen
     │
     ▼
  Phase 4  @derive                    ── desugar parse-time → handler sema         ▓ moyen
     │                                  (table DERIVABLES → BUILTIN_ATTRS)
     ▼
  Phase 5  AttrSet sur champ/classe   ── débloque réflexion read-only             ▒ faible
     │                                  (additif pur : rien ne lisait ces attrs)
     ▼
  Phase 6  AnalysesRun, un par un     ── ~15 champs hardcodés → attributs built-in ▓▓ élevé
           (inline, cold, …)             migrés isolément, ordre par `requires`

  Légende risque :  ░ nul   ▒ faible   ▓ moyen   ▓▓ élevé
```

> Les phases 0→5 sont **purement additives ou iso** côté surface ; la phase 6 touche le cœur des
> optimisations HIR et se fait **fait par fait**, jamais en bloc.

---

## 4. Phase 0 — socle `axle_attr` (L1) sans consommateur

**But** : introduire la donnée pure sans qu'aucun code ne la lise encore.

```
  crates/0-base/axle_attr/                NOUVEAU crate, #![forbid(unsafe_code)]
    src/
      lib.rs            ─ ré-exports
      id.rs             ─ AttrId (newtype u32)
      target.rs         ─ AttrTarget { Fn, Class, Field, Method, Param, Loop }
      arg.rs            ─ AttrArg { Str, Int, Bool, Ident, Path }
      attr.rs           ─ Attr { id, args, span }
      set.rs            ─ AttrSet (Default = vec vide = 0 alloc) + has/get/require/iter
      schema.rs         ─ AttrSchema { targets, arity, arg_types, runtime_reflect }
      error.rs          ─ AttrError { BadTarget, BadArity, BadArgType, … }
```

**Critère de sortie de phase** :
- `cargo build -p axle_attr` vert ;
- `tools/watchdogs/check_layers.sh` vert (le crate ne dépend que de `axle_common` + `axle_diagnostics`) ;
- `axle_internal_lint`'s `file-too-long` rule vert (chaque fichier < 450 L) ;
- `tools/watchdogs/check_no_raw_ptr_outside_unsafe.sh` vert, et les règles `axle_internal_lint` `no-panic-family` / `no-unwrap` vertes ;
- **aucun autre crate modifié** → tous les autres tests **inchangés par construction**.

> Cette phase ne peut rien casser : elle n'ajoute qu'un nœud feuille au graphe de dépendances.

---

## 5. Phase 1 — registre + résolveur sema, en double aveugle

**But** : sema produit un `AttrSet` pour chaque déclaration, **en parallèle** des chemins legacy,
sans qu'aucune décision codegen n'en dépende encore.

```
  crates/2-sema/axle_sema/src/attr/      NOUVEAU module
    mod.rs
    registry.rs        ─ AttrRegistry (table BUILTIN_ATTRS : nom → AttrSchema + handler)
    resolve.rs         ─ AttrResolver::resolve (cf. rapport 03 §1)
    names.rs           ─ attr_names.rs : SSOT des littéraux de nom
    errors.rs          ─ SemanticError::attr_* (mappe AttrError → E0xxx EXISTANTS)
    handlers/
      mod.rs
      inline.rs cold.rs link_name.rs derive.rs fp_mode.rs intrinsic.rs
      loop/ vectorize.rs unroll.rs
```

**Branchement (additif)** dans le pipeline sema (`hir_builder/pipeline/orchestrate.rs`) :

```
  orchestrate()
    │
    ├─ … passes existantes inchangées …
    │
    └─ NOUVEAU : attr_resolve_pass()           ← écrit HirFn.attrs / HirField.attrs (champs neufs)
         └─ pour chaque décl :
              AttrResolver::resolve(ast.annotations, target) -> AttrSet
              puis  debug_assert_eq!(legacy_view(decl), attrs_view(decl))
                                                  ▲
                                                  └─ NE PANIQUE QU'EN TEST ; release = no-op
```

**Ce qui est figé ici** :
- le **snapshot des diagnostics** (§2) — chaque `compile_fail` lié à une annotation voit son `E0xxx`
  enregistré comme attendu ;
- la **table d'équivalence** legacy↔attr pour `link_name`, `vectorize`, `unroll`, `derive`.

**Critère de sortie** :
- tous les `compile_pass` compilent, tous les `compile_fail` échouent avec le **même** code ;
- `crates/2-sema/axle_sema/tests/invariants.rs` vert ;
- en build de test, **aucun `debug_assert_eq!` d'égalité ne se déclenche** sur tout le corpus ;
- codegen **n'a pas changé d'une ligne** (il lit encore exclusivement le legacy).

> À la fin de la phase 1, le nouveau moteur **existe et est prouvé équivalent**, mais **inerte** en
> production. Toutes les bascules suivantes ne font que *déplacer un lecteur* d'un champ déjà validé.

---

## 6. Phase 2 — bascule de `@link_name` (le pilote)

Choisi en premier car c'est le cas le plus simple : **un** champ (`HirFunction.link_name`), **un**
lecteur (l'émission du symbole en codegen), validation déjà spécifiée (rapport 03 §3).

```
  AVANT                                   APRÈS bascule
  ─────                                   ─────────────
  sema: function/mod.rs                   sema: LinkNameHandler::validate + ::stamp
        if a.name != "link_name" {…}            (plus de string-match ; passe par le registre)
        pipeline/front.rs y réécrit le
        symbole mangé de crate
                                          codegen: lit f.attrs.get(LINK_NAME)
  codegen: lit f.link_name                        au lieu de f.link_name
```

Séquence (chaque sous-étape compile et garde le corpus vert) :

```
  2.a  LinkNameHandler::{validate,stamp} actifs ; f.link_name TOUJOURS calculé en double
  2.b  debug_assert_eq!(f.link_name, f.attrs.get_str(LINK_NAME)) — vert sur tout le corpus
  2.c  codegen bascule : lit f.attrs.get_str(LINK_NAME)         ← un seul site changé
  2.d  retrait du string-match legacy (function/mod.rs) + du champ f.link_name
       └─ autorisé car 2.b est resté vert sur tout le corpus + invariants
```

**Critère de sortie** : `compile_fail/link_name_*` gardent leur `E0xxx` ; `compile_pass` utilisant
`@link_name` produisent le **même symbole** (vérifié par le harness codegen `samples.rs`).

> Cette phase sert de **patron répétable** pour toutes les suivantes. Si elle se passe sans heurt,
> les phases 3–5 ne sont que des variantes plus volumineuses du même geste.

---

## 7. Phase 3 — bascule de `@vectorize` / `@unroll`

**Particularité** : le hint vit dans un `enum VectorizeHint` (`axle_common/src/vectorize.rs`)
**recopié sur dix-neuf fichiers** AST→HIR→codegen (rapport 01). La bascule supprime la propagation.

```
  AVANT (19 fichiers touchent VectorizeHint)        APRÈS (2 fichiers)
  ┌──────────────────────────────────────┐         ┌────────────────────────────┐
  │ parser → AST.hint                     │         │ handler loop/vectorize.rs  │
  │   ↓ copie                              │   ──►   │   valide + stampe l.attrs  │
  │ lowering → HIR.hint                    │         │ attr_emit/loop_attrs.rs    │
  │   ↓ copie                              │         │   lit l.attrs → métadonnée │
  │ codegen → métadonnée LLVM (latch)     │         │                            │
  │  (+ 14 sites de passage)               │         └────────────────────────────┘
  └──────────────────────────────────────┘
```

Séquence :

```
  3.a  VectorizeHandler / UnrollHandler stampent l.attrs ; HIR.hint TOUJOURS rempli en double
  3.b  debug_assert_eq!(l.hint, l.attrs.get(VECTORIZE/UNROLL)) — vert sur le corpus
  3.c  attr_emit/loop_attrs.rs lit l.attrs ; codegen ne lit plus l.hint
  3.d  retrait de VectorizeHint des sites de simple passage ; le type reste UNIQUEMENT
       dans le handler (forme interne) ou disparaît au profit d'AttrArg
```

**Critère de sortie** : la **même** métadonnée LLVM de boucle est émise (vérifiable par diff IR sur
les `compile_pass` qui vectorisent) ; `compile_fail/vectorize_bad_target.*` garde son `E0xxx` ;
`axle_internal_lint`'s `file-too-long` rule montre la **baisse** de surface (17→2).

---

## 8. Phase 4 — bascule de `@derive`

**Particularité** : `@derive` est aujourd'hui le **bon** motif (table `DERIVABLES`, desugar
**parse-time**, `axle_parser/.../derive/mod.rs`). La migration ne le « corrige » pas — elle le
**déplace en sema** pour qu'il vive dans le **même registre** que tout le reste, sans changer ce
qu'il génère.

```
  AVANT : desugar au PARSE-TIME                APRÈS : handler au SEMA-TIME
  ┌────────────────────────────┐              ┌──────────────────────────────┐
  │ parser voit @derive(Eq,…)  │              │ parser conserve l'annotation │
  │   consulte table DERIVABLES│     ──►       │   brute (pas de desugar)     │
  │   injecte les impls dans   │              │ DeriveHandler::stamp (sema)  │
  │   l'AST immédiatement       │              │   consulte DERIVABLE_NAMES   │
  │                            │              │   injecte les impls dans HIR │
  └────────────────────────────┘              └──────────────────────────────┘
```

> Risque spécifique : le **moment** d'injection change (parse → sema). Mitigation : le snapshot
> de phase 1 inclut les **impls générés** par `@derive` (forme HIR), comparés avant/après bascule.

Séquence :

```
  4.a  DeriveHandler::stamp injecte les impls EN SEMA ; le desugar parse-time reste actif (double)
  4.b  debug_assert : ensemble d'impls (parse-time) == ensemble d'impls (sema), par classe dérivée
  4.c  bascule : le pipeline consomme les impls produits par le handler
  4.d  retrait du desugar parse-time ; DERIVABLES → DERIVABLE_NAMES dans BUILTIN_ATTRS
```

**Critère de sortie** : les `compile_pass` utilisant `@derive` produisent le **même HIR final** ;
`compile_fail/derive_on_function.*` (cible illégale) garde son `E0xxx`.

---

## 9. Phase 5 — `AttrSet` sur champ / classe (réflexion read-only)

**But** : donner un `AttrSet` à `HirField` et `HirTypeDef::Class` (rapport 01 §3 : aujourd'hui
**aucun** stockage). C'est **purement additif** : rien ne lisait ces attributs auparavant, donc
**rien ne peut régresser**.

```
  HirField   { name, ty, span }            →  HirField   { name, ty, span, attrs }
  HirTypeDef::Class { …, fields }          →  HirTypeDef::Class { …, fields, attrs }
                                                                          ▲
                                              champ neuf, par défaut AttrSet vide (0 alloc)
```

Ce que cela débloque **immédiatement** (sans nouvelle feature de surface) :
- les vues `reflect::fields_of / attrs_of` (rapport 03 §4) deviennent **calculables** ;
- le LSP peut exposer les `@…` de champ en hover / complétion (rapport 02) ;
- les `@Entity` / `@Column` sont **représentables** (stockés, lisibles) — **mais le lowering ORM
  reste non activé** (feature future, conforme à « pas de feature »).

**Critère de sortie** : `AttrResolver` peuple `field.attrs` ; les vues `reflect` renvoient des
résultats cohérents en test unitaire ; **aucun** `compile_pass` / `compile_fail` ne bouge (additif).

> C'est la phase qui « ouvre la porte » de la réflexion sans la franchir : la donnée existe,
> les requêtes compile-time fonctionnent, mais aucun octet runtime n'est émis (rapport 04).

---

## 10. Phase 6 — faits compilateur (`AnalysesRun`), un par un

La phase la plus risquée : **une quinzaine de champs hardcodés** sur `HirFunction`
(`axle_hir/src/program/function.rs`), suivis par `AnalysesRun` (`axle_hir/src/program/analyses_run.rs`,
un bit par analyse) **synchronisé sur autant de sites** (`git grep -c analyses_run crates/`). On ne
migre **jamais** en bloc — **un fait à la fois**, dans l'ordre imposé par les dépendances
(`requires`).

```
  ORDRE DE MIGRATION (du moins couplé au plus couplé) :

   1. intrinsic     ── pas de dépendance ; bool pur
   2. may_throw     ── pas de dépendance
   3. cold          ── requires: []        (hint, lu par codegen pour le placement)
   4. inline        ── requires: []        (hint, lu par l'inliner HIR)
   5. fp_mode       ── requires: []        (mode, lu par codegen FP)
   6. purity        ── requires: [intrinsic] (consommé par cold/DCE)
   7. termination   ── requires: [purity]
   …                ── chaque suivant déclaré APRÈS ses dépendances dans le registre
```

Gabarit pour **chaque** fait `X` :

```
  6.X.a  enregistrer XHandler dans BUILTIN_ATTRS avec requires: [deps de X]
  6.X.b  la passe d'analyse de X stampe ÉGALEMENT f.attrs.set(X, …)  (en plus de f.x_legacy)
  6.X.c  debug_assert_eq!(f.x_legacy, f.attrs.get(X)) sur tout le corpus
  6.X.d  basculer le(s) lecteur(s) de X (codegen et/ou passes HIR aval) vers f.attrs.get(X)
  6.X.e  retirer f.x_legacy + son bit AnalysesRun + ses sites de synchro pour X uniquement
  6.X.f  le registre VÉRIFIE l'ordre via `requires` (remplace la prose « must run after »)
```

Bénéfice structurel à la fin de la phase 6 :

```
  AVANT                                   APRÈS
  ─────                                   ─────
  AnalysesRun { un bit par analyse }      (supprimé)
  autant de sites de flip/check           registre : requires déclaratif
  ordre des passes EN PROSE               ordre VÉRIFIÉ (échec compile si dépendance manquante)
  « ajouter une analyse = bit+flip+check »  « ajouter une analyse = 1 handler enregistré »
```

> **Pourquoi en dernier** : ces faits pilotent les **optimisations HIR** (inline, DCE, placement).
> Une erreur de bascule y change la *performance* du binaire émis, pas seulement un diagnostic.
> En les migrant un par un, après que le patron a été rodé sur les phases 2–5, chaque bascule reste
> un changement minuscule, prouvé par `debug_assert_eq!` sur tout le corpus avant retrait.

---

## 11. Invariants à ne jamais casser (check-list par étape)

À exécuter **à la fin de chaque (sous-)phase** — aucune n'est optionnelle :

```
  [ ]  compile_pass      → tous compilent (aucun is_failed)
  [ ]  compile_fail      → tous is_failed AVEC le même E0xxx (snapshot identique)
  [ ]  pending_features  → restent pending (le moteur ne les active pas)
  [ ]  crates/2-sema/axle_sema/tests/invariants.rs         → vert (CONV-034)
  [ ]  crates/0-base/axle_hir/src/program/invariants.rs    → vert (debug_assert d'égalité)
  [ ]  tools/watchdogs/check_layers.sh        → axle_attr reste L1 ; pas de dépendance montante
  [ ]  `axle_internal_lint`'s `file-too-long` rule  → aucun fichier > 450 L
  [ ]  axle_internal_lint no-panic-family + no-unwrap → 0 panic/unwrap en prod
  [ ]  tools/watchdogs/check_no_raw_ptr_outside_unsafe.sh → axle_attr 100 % safe
  [ ]  contrat fondateur : codegen ne lit QUE l'AttrSet résolu (jamais l'AST/HIR brut)
```

> Tant qu'un `debug_assert_eq!` d'égalité existe (fenêtre de coexistence), il **est** le test :
> il échoue *avant* tout retrait si le nouveau chemin diverge de l'ancien d'un seul cas.

---

## 12. Nouveaux watchdogs et leur calendrier d'activation

Cinq watchdogs (détaillés rapport 05 §7) sont introduits **au moment où ils deviennent
applicables**, pas avant (un watchdog qui ne peut rien vérifier est du bruit) :

| Watchdog | Active en | Garantit |
|---|---|---|
| `check_attr_name_is_constant.sh` | Phase 1 | aucun littéral de nom d'annotation hors `attr_names.rs` |
| `check_attr_has_handler.sh` | Phase 1 | toute entrée de `BUILTIN_ATTRS` a un handler enregistré |
| `check_no_string_match_annotation.sh` | Phase 2 | plus de `if a.name == "…"` en sema (string-match interdit) |
| `check_no_vectorize_hint_passthrough.sh` | Phase 3 | `VectorizeHint` n'apparaît plus comme champ de simple passage |
| `check_no_reflect_table_without_use.sh` | Phase 5 | aucune table runtime émise sans site de réflexion dynamique réel |

```
  Phase 1 ──► +check_attr_name_is_constant, +check_attr_has_handler
  Phase 2 ──► +check_no_string_match_annotation
  Phase 3 ──► +check_no_vectorize_hint_passthrough
  Phase 5 ──► +check_no_reflect_table_without_use
  Phase 6 ──► (les watchdogs ci-dessus suffisent ; AnalysesRun disparaît, plus de bit à garder)
```

> Chaque watchdog est ajouté **dans la même PR** que la phase qui le rend vrai, et **jamais
> désactivé ensuite** — il devient une cliquet anti-régression définitif.

---

## 13. Procédure de retrait d'un mécanisme legacy (gabarit)

Le retrait est l'étape la plus dangereuse : c'est le seul moment où l'on **supprime** du code dont
dépendait la production. Gabarit strict, identique pour `link_name`, `VectorizeHint`, les bits
`AnalysesRun`, etc. :

```
  PRÉ-CONDITIONS (toutes obligatoires avant la moindre suppression) :
    1. le nouveau chemin est actif et lu en production par le(s) consommateur(s)
    2. le debug_assert_eq!(legacy, attr) est resté vert sur tout le corpus + invariants
    3. le snapshot des E0xxx est identique à celui figé en phase 1
    4. le watchdog correspondant (§12) est en place et vert

  RETRAIT (dans une PR dédiée, séparée de la bascule) :
    a. supprimer le champ legacy + son calcul + ses sites de synchro
    b. supprimer le debug_assert_eq! devenu sans objet (le legacy n'existe plus)
    c. relancer la check-list §11 intégralement
    d. si un watchdog rougit → la PR est rejetée, le legacy reste (rollback trivial : la PR
       de bascule n'est PAS touchée)
```

> Bascule et retrait sont **deux PR distinctes**. Cela garantit qu'un retrait raté se *revert* sans
> ramener le code dans l'état pré-moteur — la bascule (sûre, prouvée) reste acquise.

---

## 14. Plan de repli (rollback) par phase

| Phase | Si problème détecté… | Repli |
|---|---|---|
| 0 | crate ne build pas / casse les couches | revert du crate `axle_attr` ; **zéro impact** (aucun consommateur) |
| 1 | `debug_assert` d'égalité se déclenche | le moteur est inerte en prod → on **corrige le handler** sans urgence ; codegen lit encore le legacy |
| 2–4 | un `compile_fail` change de couleur | revert de la **PR de bascule** uniquement ; le legacy reprend la main intact |
| 5 | une vue `reflect` est incohérente | additif pur → on **retire la lecture** de `field.attrs` ; le champ vide reste sans effet |
| 6 (un fait) | perf/IR diverge sur un fait `X` | revert de la **bascule de X seule** ; les autres faits déjà migrés ne bougent pas |

```
  PROPRIÉTÉ DE SÛRETÉ GLOBALE
  ┌────────────────────────────────────────────────────────────────────────┐
  │  À tout instant t de la migration, il existe un revert d'AU PLUS UNE PR │
  │  qui ramène l'arbre à un état vert connu — SANS défaire les phases déjà │
  │  acquises. La granularité « un fait / un handler / une PR » est ce qui  │
  │  rend cette propriété vraie.                                            │
  └────────────────────────────────────────────────────────────────────────┘
```

---

## Conclusion du sprint

La migration ne « réécrit » jamais l'existant : elle **dédouble**, **prouve l'égalité**,
**bascule un lecteur**, puis **retire le legacy** une fois l'égalité acquise sur tout le corpus
(`compile_pass` + `compile_fail` + invariants). Les annotations de surface
(`@link_name`, `@vectorize`, `@unroll`, `@derive`) passent en premier comme rodage du patron ;
les **faits compilateur** d'`AnalysesRun` — qui pilotent les optimisations HIR — passent en
dernier, **un par un**, chacun gardé par un `debug_assert_eq!` et un watchdog. À l'arrivée :

```
  une grammaire d'annotation par nom   → un moteur (axle_attr + registre + un fichier par handler)
  AnalysesRun + ses sites de synchro    → ordre déclaratif vérifié (requires)
  ORM / réflexion irreprésentables      → représentables, résolus compile-time, zéro coût par défaut
  « ajouter une annotation = N endroits »→ un handler enregistré (utilisateur OU compilateur)
```

…sans une seule feature ajoutée, sans un `compile_fail` qui s'éteint, sans un octet de métadonnée
runtime émis tant qu'aucun site de réflexion dynamique réel ne l'exige.

---

*Fin du document 06 — dernier du sprint-10. Retour à l'index : `README.md`.*
