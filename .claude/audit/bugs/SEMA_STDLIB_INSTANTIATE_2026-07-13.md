# Sema bugs — Instanciation de classe stdlib synthétisée

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur le chemin de synthèse d'une classe stdlib
depuis les métadonnées bitcode — `stdlib_class/synthesize.rs` (synthèse
per-classe, layout hérité, choix heap/handle, ctor), `generic_template.rs`
(reconstruction d'un template générique + remap d'ids par nom),
`register_methods.rs` (une `HirFunction` par méthode + `method_tables`), et
`instantiate/match_type_fold.rs` (collapse d'un `match type` une fois les
args concrets). On traque : récursion non gardée sur la chaîne `extends` /
`implements`, fallback identité de `TypeId`/`FunctionId`/`MethodId` (canal de
drift CONV-001), décalage de slots de méthode entre le build stdlib et le
programme user, et double comptage de node-ids.

---

## Résumé

Aucun `.unwrap()` / `panic!` / `Span::dummy()` de production dans les quatre
fichiers (les seuls hits sont sous `#[cfg(test)]`). Le chemin nominal est
verrouillé par le build stdlib complet + le corpus. Les failles sont
**structurelles et latentes** : la synthèse fait confiance à des métadonnées
supposées bien formées et se protège par du remap-par-nom dont plusieurs
maillons retombent silencieusement à l'identité — exactement le canal de
drift que la sprint-11 (`SEMA_GENERICS_MONOMORPH`) avait laissé ouvert (B2-B5).
Un nouveau maillon fragile apparaît : la synthèse **récursive** de la chaîne
d'héritage n'a **aucune garde de cycle** et insère le `TypeId` de la classe
*après* avoir déjà recursé sur le parent.

**Verdict :** pas de bloquant actif ; une faille de robustesse S2-latente
(récursion non gardée → stack overflow du compilateur sur métadonnée cyclique)
et un faisceau de drifts par identité à durcir (S3), tous inatteignables tant
que `stdlib_meta.bin` reste sain.

---

## Findings

### [S2] Récursion `extends` / `implements` sans garde de cycle → stack overflow du compilateur

**Problème.** `synthesize` synthétise le parent **avant** d'enregistrer la
classe courante : la garde de ré-entrance `lookup_type` (synthesize.rs:32-34)
ne devient vraie qu'à `insert_type` **ligne 153**, alors que la récursion
parent part **ligne 65-68** :

```
let parent_id = class_export.extends.first()
    .and_then(|parent_name| synthesize(ctx, parent_name, span));   // :68
...
let type_id = ctx.program.push_type(type_def);                     // :152
ctx.naming.ids.insert_type(class_name.to_string(), type_id);       // :153
```

Une chaîne cyclique dans les métadonnées (`A extends B`, `B extends A`) fait
donc : `synthesize(A)` → `:68 synthesize(B)` → `:68 synthesize(A)` — et `A`
n'est **pas** encore dans `types_by_name` (son `insert_type` est bloqué en
aval, ligne 153) → récursion infinie → **stack overflow → abort du
compilateur** (SIGSEGV, sans diagnostic). Même schéma pour les traits
(`:96-101`, `synthesize_trait`) et pour `build_type_map`
(generic_template.rs:137-140, `.or_else(|| synthesize(...))`).

**Pourquoi.** Les métadonnées sont générées par `axle_stdlib/build.rs` (donc
« saines par construction »), mais rien dans la synthèse ne le **défend** : un
`.axle` stdlib avec un `extends` circulaire, ou un `stdlib_meta.bin` corrompu,
crashe le compilateur au lieu de lever un diagnostic. C'est la classe de bug
« confiance aveugle dans une donnée externe » que la constitution proscrit.

**Correction.** Réserver l'id et l'insérer **avant** la récursion parent
(insertion en deux temps : `push_type` d'un placeholder + `insert_type`, puis
back-fill de `base`/`fields` après le parent), OU passer un `HashSet<&str>`
« en cours de synthèse » et lever `SemanticError::stdlib_metadata_*` sur un
cycle. Aligne le patron sur `preregister_ids::take_type`
(preregister_ids.rs:40-55) qui réserve le slot *up-front*.

**Réf.** synthesize.rs:65-68, :96-101, :152-153 ; generic_template.rs:137-140.

---

### [S3] Fallback identité de `TypeId` dans `build_type_map` (drift CONV-001, à confirmer)

**Problème.** `build_type_map` n'insère dans la map que les noms résolus ;
un nom non résolu est **omis**, donc laissé à l'identité par le closure de
réécriture (generic_template.rs:69) :

```
let map_t = |t: &HirType| map_user_ids(t, &|id| *type_map.get(&id).unwrap_or(&id));
```

Un `TypeId` build-relatif qui n'entre pas dans la map (`build_type_map:142`
n'insère que sur `Some(uid)`) reste tel quel dans le corps reconstruit. S'il
**collision** avec un `TypeId` user, la méthode template lit la **mauvaise
layout** de classe (GEP de champ / vtable) — miscompile silencieux, aucune
analyse ultérieure ne le rattrape (le commentaire :118-124 le reconnaît).

**Pourquoi.** C'est la continuation directe de B3/B4 de la sprint-11
(`SEMA_GENERICS_MONOMORPH`, différés) : la sûreté repose sur la
**complétude** du name-table `GenericBodyRefs`, pas sur une résolution
noisy-fail. Contrairement au `String`/`Function` drift (generic_template.rs:88-95)
qui, lui, **échoue bruyamment** via `stdlib_metadata_id_drift`, le `TypeId`
n'a **pas** de défense symétrique.

**Correction.** Symétriser sur le modèle du `IdDrift` string/function :
un `TypeId` non résolu → `SemanticError::stdlib_metadata_id_drift("type", …)`
et `return None`, au lieu de l'identité silencieuse. À faire avec l'analyse
dédiée de complétude de `type_map` réclamée par la sprint-11.

**Réf.** generic_template.rs:69, :142 ; cf. sprint-11 B3.

---

### [S3] Un overload droppé décale les `MethodId` — miscompile gardé uniquement par l'abort d'erreur

**Problème.** `register_methods` fait `continue` sans pousser dans `method_ids`
quand `synthesise_generic_template_fn` renvoie `None`
(register_methods.rs:75-79) ; `method_idx = method_ids.len()` (:91) prend
alors le slot du suivant. Or `remap_template_method_slots` (generic_template.rs:195-250)
mappe les slots stdlib → user par `(short name, k-ième occurrence)`. Un
overload absent côté user **décale** le k-ième appariement des overloads
suivants du même nom → un `self.method(…)` interne du corps template est
remappé vers le **mauvais** `MethodId` → dispatch vers la mauvaise méthode.

**Pourquoi.** Le seul rempart est que le `None` a **déjà** levé un diagnostic
(`stdlib_metadata_id_drift` dans le template, ou `stdlib_method_missing_metadata`
en amont), donc la compilation s'arrête avant codegen. La correction (le
mauvais slot) n'est donc jamais *émise* — mais l'invariant est
« abort-on-error », pas structurel. Si une évolution rendait ce `None`
non fatal (skip légitime), le décalage deviendrait un miscompile réel.

**Correction.** Réserver un slot « trou » (pousser un placeholder ou un
`Option<FunctionId>`) pour préserver l'alignement positionnel des slots
même sur un drop, de sorte que le remap-par-ordinal reste correct
indépendamment de l'abort. Documenter explicitement le couplage
`drop ⇒ error ⇒ abort`.

**Réf.** register_methods.rs:75-79, :91-99 ; generic_template.rs:219-235.

---

### [S3] Node-ids du template tirés du compteur `ctx`, pas de `program.next_node_id` (à confirmer)

**Problème.** `synthesise_generic_template_fn` réalloue les node-ids du corps
via `ctx.with_node_ids(...)` (generic_template.rs:82-83), le compteur de
lowering. Ce compteur est publié sur `program.next_node_id` seulement au
`freeze()` (cf. `SEMA_ID_TABLE_FREEZE`). Tant que la synthèse tourne
**avant** freeze (chemin nominal : un `new HashMap()` en corps user), c'est
cohérent. Mais si une instanciation **paresseuse** déclenchait `synthesize` /
`synthesise_generic_template_fn` **après** freeze (depuis une transform
tardive), les node-ids sortiraient d'un compteur non avancé par les passes
post-freeze → **collision de `HirNodeId`** → aliasing d'analyses indexées par
node-id.

**Pourquoi.** Deux compteurs de node-ids (ctx pré-freeze / program post-freeze)
synchronisés en un seul point ; toute synthèse post-freeze via `ctx` viole
l'invariant.

**Correction.** Confirmer qu'aucune passe post-freeze ne réentre dans
`synthesize`. Si le doute subsiste, router `with_node_ids` vers
`program.next_node_id` une fois figé. Croiser avec `SEMA_ID_TABLE_FREEZE` [S2].

**Réf.** generic_template.rs:62-63, :82-83 ; orchestrate.rs:236.

---

### [S4] `match type` non exhaustif → faux positif si `rewrite_ty` laisse un `TypeParam`

**Problème.** `fold` choisit l'arm par `rewrite_ty(p) == scrut`
(match_type_fold.rs:89-102). Si la map d'instanciation laisse le scrutinee à
l'identité (un `TypeParam` non substitué — même famille que le drift TypeId
ci-dessus), aucun arm `Exact` ne matche, le `Wildcard` échoue, et on pousse
`NonExhaustive` → diagnostic `match_not_exhaustive` **spurieux** sur du code
stdlib pourtant correct.

**Correction.** Lié à la complétude de la substitution (S3 ci-dessus) ; une
fois le drift TypeId noisy-fail, ce faux positif disparaît. Sinon, distinguer
« scrutinee resté générique » (bug interne → internal_err) de « vrai
non-exhaustif » (diagnostic user).

**Réf.** match_type_fold.rs:89-108.

---

### [S4] `is_regular_heap` re-dérive une classification par lookup métadonnée

**Problème.** `synthesize` recalcule `is_regular_heap` en refaisant un
`lookup_function` par méthode pour tester `!f.is_native`
(synthesize.rs:168-177), alors que `register_methods` (appelé juste après,
:188) refait la même distinction native/body. Deux dérivations parallèles du
même fait « la classe a-t-elle un corps compilé ? » ; un jour où l'une filtre
différemment (ctor exclu d'un côté seulement), le choix heap/handle diverge de
la table de méthodes.

**Correction.** Calculer la classification une fois et la passer à
`register_methods`, ou lire un champ métadonnée dédié.

**Réf.** synthesize.rs:168-177.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | **S2** (à conf.) | synthesize.rs:65-68/152-153 | Récursion `extends`/`implements` sans garde ni id réservé → stack overflow sur métadonnée cyclique | Réserver l'id avant la récursion parent + garde de cycle |
| 2 | S3 (à conf.) | generic_template.rs:69/142 | `TypeId` non résolu laissé identité (défense asymétrique vs string/fn) → mauvaise layout | Noisy-fail symétrique `stdlib_metadata_id_drift` |
| 3 | S3 | register_methods.rs:75-99 | Drop d'overload décale les `MethodId` ; miscompile gardé seulement par abort-on-error | Slot placeholder pour préserver l'alignement |
| 4 | S3 (à conf.) | generic_template.rs:82-83 | Node-ids tirés du compteur `ctx` ; collision si synthèse post-freeze | Confirmer / router vers `program.next_node_id` |
| 5 | S4 | match_type_fold.rs:89-108 | Faux `match_not_exhaustive` si `TypeParam` non substitué | Dépend du S3 ; distinguer bug interne vs user |
| 6 | S4 | synthesize.rs:168-177 | `is_regular_heap` re-dérive la classification native/body | Calculer une fois, passer à `register_methods` |

**Aucun crash actif** : la synthèse est saine sur un `stdlib_meta.bin`
cohérent. Le travail est du durcissement noisy-fail (aligné sur le
`stdlib_metadata_id_drift` déjà en place pour string/function) plus la garde
de cycle sur la récursion d'héritage — la seule faille qui peut faire tomber
le compilateur plutôt que de miscompiler en silence.
