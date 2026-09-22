# Contrat sema↔codegen — Clé de monomorphisation générique

**Date:** 2026-07-13
**Lens:** CONTRAT de la clé de monomorphisation. Comment une instance
générique (`ArrayList<File>`, une fonction libre générique) est
**identifiée** et **dédupée**, quel champ porte l'instanciation, et comment
la cohérence sema↔codegen est garantie (même clé ⇒ même `TypeId` ⇒ même
named struct LLVM). Angle : l'unicité de l'instance est-elle
**structurellement garantie** ou repose-t-elle sur une discipline de cache ?
Que se passe-t-il si un `TypeParam` non substitué **fuit** jusqu'au codegen ?

---

## Résumé

La monomorphisation vit **entièrement en sema** (`hir_builder/stdlib_class/`
+ le sous-dossier `instantiate/`) ; codegen **lit** ce que sema a matérialisé
(named struct indexé par `TypeId.0`, symboles de méthode déjà manglés) et ne
re-dérive **jamais** la clé depuis les type args — CONV-001 explicité
`program_codegen.rs:438-441` (« codegen reads the field rather than
re-deriving it from the class's `type_params` / `type_args` shape »).

Mécanique de la clé :

- **Clé = `(template_id, instantiation_key(args))`** où
  `instantiation_key = format!("{args:?}")` (Debug structurel du
  `Vec<HirType>`), `instantiate/mod.rs:82-84,317`. Cache :
  `generic_instances: HashMap<(TypeId, String), TypeId>` (`lower_ctx.rs:105`),
  hit `mod.rs:318`, insert `mod.rs:428`. Cache jumeau pour les fonctions
  libres : `free_fn_instances` (`lower_ctx.rs:106-109`, `free_fn.rs:78-119`).
- **La clé porte sur les args concrets (identité de type), pas sur les
  dimensions FFI.** C'est le point de correction central :
  `ArrayList<File>` ≠ `ArrayList<Socket>` bien que les deux partagent la
  dimension FFI `i64` (`mod.rs:22-28,314-317`), verrouillé par
  `test_instantiation_key_distinct_class_args_differ` /
  `test_instantiation_key_identical_args_match` (`mod.rs:440-458`).
- **Deux noms** : lisible `ArrayList<File>` pour diagnostics/HIR
  (`mod.rs:334-335`), et symbole FFI manglé
  `__axle_stdlib_{stem}_{Class}_{T…}_{method}` via `mangle_generic_method`
  (`axle_common/src/abi/stdlib_symbol.rs:104-126`), appliqué au clone de
  méthode (`method_clone.rs:89-99,159`).
- **Cohérence sema↔codegen** : même clé → même `instance_id` (cache) ; même
  `TypeId.0` → un seul named struct (`decl_types.rs:28-45`). Les corps de
  template ne sont **pas** émis (`is_template_body`, stampé
  `template_body.rs:49`, lu `program_codegen.rs:442-444`).

Aucun **S1/S2 actif**. Mais l'unicité et l'absence de collision reposent sur
**deux propriétés non garanties par les types** : l'**injectivité du `Debug`
dérivé de `HirType`** (S3) et l'**absence de garde write-once sur la table de
types HIR** (`push_type` append-only, S3) — plus un **placeholder i8 muet**
pour un `TypeParam` fuité qui, contrairement à `Error`, ne lève aucune erreur
(S2-latent).

---

## Matrice de couverture

| Étape | Site | Fait / clé | État |
|---|---|---|---|
| Lookup template | `instantiate/mod.rs:216` (+ synth paresseuse `:227`) | `template_id` | ✅ |
| Vérif arité | `mod.rs:261-269` | args.len == type_params.len | ✅ avant subst |
| Construction clé | `mod.rs:82-84,317` | `(template_id, format!("{args:?}"))` | ⚠️ Debug (F1) |
| Dédup (hit) | `mod.rs:318` | retourne `existing` TypeId | ✅ |
| Subst champs / TypeParam | `subst.rs:131-204` | `TypeParam(i) → args[i]` | ✅ hors-borne → `Error` (`:143-153`) |
| Subst corps méthode | `body_subst.rs:44-77` | + `User(template)→User(instance)` | ✅ |
| Clone méthodes | `mod.rs:386-399` (boucle stricte) | `fid_map` template→instance | ✅ pas de `filter_map` décalant |
| Rebuild table dispatch | `table_rebuild.rs:44-75` | clés courtes remappées via `fid_map` | ✅ dispatch sur clones |
| Push instance | `mod.rs:339` (`push_type`) | id = `types.len()` | ⚠️ pas de freeze (F3) |
| Insert cache | `mod.rs:428` | `generic_instances.insert` | ✅ |
| Mangling symbole | `stdlib_symbol.rs:104-126`, `method_clone.rs:89-99` | `__axle_stdlib_…_{T}_…` | ✅ dans `axle_common` (SSOT) |
| Skip corps template | `program_codegen.rs:442-444` | `is_template_body` | ✅ CONV-001 |
| Map TypeId→struct | `decl_types.rs:28-45` | `register_user_type(id.0)` | ✅ 1:1 |
| TypeParam résiduel | `types.rs:340` | → `i8` **muet** | ⚠️ (F2) |

---

## Findings

> **Revérifié le 14 septembre 2026.** F3 change de sens : la table de types est
> bien un `push` nu sans `freeze`, mais l'imiter sur la table de fonctions est
> désormais **contre** une décision documentée — CONV-027 pose les vecteurs
> indexés par id comme append-only par construction (« `push_*` mints the id
> from the table length and an append moves no id already handed out »), et
> `check_program_tables_pushed_through_one_door.sh` en tient la moitié porte
> unique. Ce qui survit est le constat, pas la recommandation.


### [S3] F1 — L'unicité d'instance repose sur l'injectivité du `Debug` dérivé de `HirType`, non sur un `Eq`/`Hash`

**Problème.** La clé de dédup est `format!("{args:?}")` — la sérialisation
`Debug` du `Vec<HirType>` (`mod.rs:82-84`). `HirType` n'est **volontairement
pas** `Eq`/`Hash` (payloads flottants, `mod.rs:64-81`), d'où l'usage du
rendu `Debug` comme clé canonique. La correction de la dédup dépend donc
entièrement de **deux propriétés du `Debug`** :
- **injectivité** — deux `Vec<HirType>` distincts ne doivent jamais rendre
  la même string, sinon **collision** : un `TypeId` pour deux instances
  distinctes → un `type_args` partagé → miscompile (le « frozen-return hole »
  que le design ferme, `mod.rs:22-28`) ;
- **déterminisme/canonicité** — des args identiques doivent rendre la même
  string, sinon **double-instanciation** : deux `TypeId` pour la même
  instance → deux `push_type`, deux named structs.

**Pourquoi.** C'est un contrat de correction porté par une représentation
textuelle dérivée, **pas** par le système de types. Un ajout de champ à
`HirType` (ou à un type imbriqué) dont le `Debug` n'imprimerait pas une
distinction sémantique (ex. deux variantes rendant `"User(TypeId(3))"` alors
qu'elles diffèrent sur un champ non-Debug) rouvrirait le canal de collision
**silencieusement**. La seule défense actuelle est le jeu de tests
`mod.rs:440-458`, pas une garantie structurelle.

**Correction.** À terme, doter `HirType` d'une clé de mono **canonique
explicite** (une projection injective vérifiée, p. ex. un encodage
structurel `Eq`+`Hash` réservé au keying, distinct du type porteur de
payloads). À défaut, élargir la couverture de tests aux types imbriqués
(`ArrayList<ArrayList<File>>`, nullable, arrays) pour ancrer l'injectivité.

**Réf.** `crates/axle_sema/src/hir_builder/stdlib_class/instantiate/mod.rs:64-84,314-318,440-458` ;
`crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs:105`.

### [S2] F2 (latent) — Un `TypeParam` non substitué atteignant codegen devient un `i8` muet, sans erreur

**Problème.** `HirTypeMapper::map` mappe `TypeParam(_) → i8` (`types.rs:340`)
— un placeholder zéro-sized « qui émet sans crasher ». Le commentaire
(`types.rs:331-339`) précise que cela n'est censé arriver que pour un **corps
de template** (jamais appelé, jamais alloué). Contrairement à l'arm `Error`
qui lève un `internal_err` (`types.rs:328-330`), `TypeParam` **ne lève
rien**.

**Pourquoi.** Si un drift template/instance laissait fuiter un `TypeParam`
non substitué dans une **instance réelle** (args stale, substitution
incomplète sur un chemin imbriqué, `match type` non collapsé), sa donnée
serait silencieusement représentée comme un `i8` de taille 1 → **corruption
de layout/ABI sans aucun diagnostic** (un champ pointeur/scalaire réduit à un
octet). Le placeholder est une commodité d'émission des corps template, pas
une garde ; il masque précisément le symptôme qu'on voudrait voir échouer
fort.

**Correction.** Distinguer les deux contextes : dans un corps émis (non
`is_template_body`), un `TypeParam` résiduel doit lever un `internal_err`
(comme `Error`), pas retomber sur `i8`. Codegen sait s'il est en train
d'émettre un corps template (`should_skip_body_emission`,
`program_codegen.rs:442-444`) — le même prédicat peut gater la sévérité du
mapping `TypeParam`. Transforme un miscompile latent en échec typé.

**Réf.** `crates/axle_codegen/src/hir_codegen/types.rs:328-340` ;
`crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs:442-444` ;
`crates/axle_sema/src/hir_builder/stdlib_class/instantiate/subst.rs:143-153`.

### [S3] F3 — La table de types HIR (`push_type`) est append-only, sans garde write-once (CONV-027)

**Problème.** `HirProgram::push_type` (`program/mod.rs:793-797`) est un
simple `Vec.push` : `id = types.len()`, aucune garde `freeze`. Les instances
génériques y sont poussées **au milieu du lowering** (`instantiate/mint.rs:59`
pour un struct, `:70` pour une classe, appelés depuis `mod.rs:319-330`) puis
patchées via `types_def_mut` (`mod.rs:395`). L'unicité des instances ne vient
d'**aucun gel structurel** — seulement de la discipline du cache
`generic_instances` + injectivité de `instantiation_key` (F1).

**Pourquoi.** CONV-027 protège les tables adressées par index contre un push
tardif qui décalerait les ids déjà observés. Ici, le gel write-once **existe**
mais côté **codegen**, sur la table de fonctions LLVM
(`program_codegen.rs:467-485`, `freeze()` + `assert!` sur `declare_function`),
**pas** sur la table de types HIR où vivent les instances. Le risque réel est
faible (codegen s'exécute après que sema a fini de peupler `types`, donc les
`TypeId.0` sont stables au moment où codegen les indexe), mais le contrat
write-once n'est pas matérialisé sur cette table — une passe sema tardive qui
`push_type`rait après une passe ayant déjà capturé des `TypeId` produirait un
décalage non détecté.

**Correction.** Documenter explicitement la frontière « `types` est
write-once après la phase d'instanciation », idéalement matérialisée par un
`freeze` miroir de celui de la table de fonctions, pour aligner le contrat
CONV-027 des deux tables indexées.

**Réf.** `crates/axle_hir/src/program/mod.rs:410-414` ;
`crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs:467-485`.

---

## Canaux de drift

| # | Fait stampé (sema) | Lu par codegen | Risque si divergence | Garde-fou |
|---|---|---|---|---|
| D1 | `instance_id` unique par `(template, Debug(args))` (`mod.rs:318,428`) | `decl_types.rs:28-45` map `TypeId.0`→struct 1:1 | collision (1 TypeId / 2 instances) ou double-inst (2 TypeId / 1 instance) | injectivité `Debug` + tests `mod.rs:440-458` — **pas** de garantie de type (F1) |
| D2 | substitution complète des `TypeParam` (`subst.rs`) | `types.rs:340` `TypeParam→i8` **muet** | corruption layout/ABI silencieuse | `is_template_body` skip corps template ; mais mapping muet si fuite (F2) |
| D3 | symbole manglé `__axle_stdlib_…_{T}_…` (`method_clone.rs:89-99`) | émet ce nom tel quel | link vers le mauvais monomorphe | mangling SSOT `axle_common::abi::stdlib_symbol` ✅ ; sync `.axle`↔native gardée par `build.rs` |
| D4 | `is_template_body` (`template_body.rs:49`) | `program_codegen.rs:442-444` skip | émission d'un corps à `TypeParam` non résolu | flag stampé, lu (CONV-001) ✅ — voir F2 pour le cas non couvert |
| D5 | `type_args` de l'instance (identité, pas dims FFI) | lu pour le layout | `File`/`Socket` collisionneraient si clé = dims | clé = args concrets, pas `mono_dims` (`mod.rs:314-316`) ✅ |

Le canal **D1** est le plus structurellement fragile (correction portée par
une string `Debug`, pas par un `Eq`) ; **D2** est le plus dangereux en cas de
fuite (i8 muet = miscompile sans diagnostic).

---

## Synthèse priorisée

| Prio | ID | Sév. | Sujet | Action |
|---|---|---|---|---|
| 1 | F2 / D2 | S2 (latent) | `TypeParam` fuité → `i8` muet (vs `Error` qui lève) | Lever `internal_err` pour un `TypeParam` résiduel hors corps template |
| 2 | F1 / D1 | S3 | Unicité d'instance = injectivité du `Debug` de `HirType`, non typée | Clé de mono canonique explicite ; élargir tests aux types imbriqués |
| 3 | F3 | S3 | Table de types HIR sans garde write-once (CONV-027) | Documenter/matérialiser le `freeze` de `types` après instanciation |

**Points sains confirmés :** codegen lit `TypeId.0`→struct sans re-dériver la
clé (CONV-001) ; corps de template non émis (`is_template_body`) ; clé sur
args concrets et non dims FFI (ferme le frozen-return hole) ; mangling en
SSOT `axle_common` ; clone de méthodes en boucle stricte préservant l'ordre
des `MethodId` ; rebuild de la table de dispatch sur les clones substitués.

**Verdict : NEEDS WORK** — pas de bug actif, mais le placeholder `i8` muet
(F2) transforme un éventuel drift de substitution en miscompile silencieux :
le durcir en `internal_err` est un gain de robustesse net et peu coûteux.
