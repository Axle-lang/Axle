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

### [S2] Récursion `extends` sans garde de cycle → stack overflow du compilateur

**Problème.** `synthesize` synthétise le parent **avant** d'enregistrer la
classe courante : la garde de ré-entrance `lookup_type` (synthesize.rs:32-34)
ne devient vraie qu'à `insert_type` **ligne 158**, alors que la récursion
parent part **ligne 65-68** :

```
let parent_id = class_export.extends.first()
    .and_then(|parent_name| synthesize(ctx, parent_name, span));   // :68
...
let type_id = ctx.program.push_type(type_def);                     // :148
ctx.naming.ids.insert_type(class_name.to_string(), type_id);       // :158
```

Une chaîne cyclique dans les métadonnées (`A extends B`, `B extends A`) fait
donc : `synthesize(A)` → `:68 synthesize(B)` → `:68 synthesize(A)` — et `A`
n'est **pas** encore dans `types_by_name` (son `insert_type` est bloqué en
aval, ligne 158) → récursion infinie → **stack overflow → abort du
compilateur** (SIGSEGV, sans diagnostic). La même fenêtre est ouverte plus
tôt encore par `lower_fields` (`:48`), qui passe par `lower_type_ref` →
`resolve_user_type_ref` (type_ref.rs:105-119) → `synthesize` : une classe
stdlib dont un champ porte son propre type suffit, sans chaîne à deux
maillons — et le doc de `resolve_user_type_ref` (type_ref.rs:103) affirme
l'inverse (« the `lookup_type` guard inside each synthesiser short-circuits
any cycle »), ce qui est vrai de `synthesize_trait`
(synthesize_trait.rs:46-52, id réservé avant la récursion `extends` :114-119)
et faux de `synthesize`. `build_type_map` (generic_template.rs:141-150,
`.or_else(|| synthesize(...))`) réentre par ce même chemin classe.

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
(preregister_ids.rs:41-61) qui réserve le slot *up-front*.

**Réf.** synthesize.rs:32-34, :48, :65-68, :148, :158 ;
type_ref.rs:103, :105-119 ; generic_template.rs:141-150.

---

### [S3] Fallback identité de `TypeId` dans `build_type_map` (drift CONV-001)

**Problème.** `build_type_map` n'insère dans la map que les noms résolus ;
un nom non résolu est **omis**, donc laissé à l'identité par le closure de
réécriture (generic_template.rs:69) :

```
let map_t = |t: &HirType| map_user_ids(t, &|id| *type_map.get(&id).unwrap_or(&id));
```

Un `TypeId` build-relatif qui n'entre pas dans la map (`build_type_map:151-152`
n'insère que sur `Some(uid)`) reste tel quel dans le corps reconstruit. S'il
**collision** avec un `TypeId` user, la méthode template lit la **mauvaise
layout** de classe (GEP de champ / vtable) — miscompile silencieux, aucune
analyse ultérieure ne le rattrape (le commentaire :114-125 le reconnaît).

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

**Réf.** generic_template.rs:69, :114-125, :151-152 ;
body_remap.rs:71 (identité) contre :73-83 (noisy-fail) ; cf. sprint-11 B3.

---

### [S3] Un overload droppé décale les `MethodId` — miscompile gardé uniquement par l'abort d'erreur

**Problème.** `register_methods` fait `continue` sans pousser dans `method_ids`
quand `synthesise_generic_template_fn` renvoie `None`
(register_methods.rs:75-79) ; `method_idx = method_ids.len()` (:91) prend
alors le slot du suivant. Le compteur d'occurrence côté **métadonnée**
(`occ`, :44-52) est avancé inconditionnellement, donc la k-ième surcharge
lit bien le k-ième corps ; c'est le slot `method_ids` qui se compacte. Or
`remap_template_method_slots` (generic_template.rs:204-258)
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

**Réf.** register_methods.rs:44-52, :62-68, :75-79, :91-99 ;
generic_template.rs:228-244.

---

### [S4] `match type` non exhaustif → faux positif si `rewrite_ty` laisse un `TypeParam`

**Problème.** `fold` choisit l'arm par `rewrite_ty(p) == scrut`
(match_type_fold.rs:89-102). Si la map d'instanciation laisse le scrutinee à
l'identité (un `TypeParam` non substitué — même famille que le drift TypeId
ci-dessus), aucun arm `Exact`/`AnyOf` ne matche ; le repli `Wildcard`
(:98-102) ne rattrape que si un arm `_` est écrit, sinon on pousse
`NonExhaustive` → diagnostic `match_not_exhaustive` **spurieux** sur du code
stdlib pourtant correct.

**Correction.** Lié à la complétude de la substitution (S3 ci-dessus) ; une
fois le drift TypeId noisy-fail, ce faux positif disparaît. Sinon, distinguer
« scrutinee resté générique » (bug interne → internal_err) de « vrai
non-exhaustif » (diagnostic user).

**Réf.** match_type_fold.rs:89-102, :117-119.

---

### [S4] Le verdict handle lit la **première** occurrence d'un nom surchargé

**Problème.** `declares_native_instance_method` (synthesize.rs:397-412)
balaie `export.methods` et interroge la métadonnée par
`lookup_function(module, "Classe.methode")` — qui rend la **première**
occurrence du nom (stdlib_metadata/mod.rs:203-206). `register_methods`
(:204) balaie la même liste avec `lookup_function_nth(module, nom, occ)`
(:215-222), donc la k-ième surcharge. Sur un ensemble surchargé dont la
première entrée est un corps Axle et une suivante un `extern "C" fn`
instance, le verdict handle lit deux fois la première et répond `false` là
où la table de méthodes voit bien la surface native : le choix
heap/handle et la table de méthodes ne sont pas construits sur la même
lecture.

**Correction.** Aligner le verdict sur `lookup_function_nth` avec le même
compteur d'occurrence que `register_methods`, ou calculer la
classification une fois et la passer à `register_methods`.

**Réf.** synthesize.rs:171-173, :204, :397-412 ;
axle_hir/src/stdlib_metadata/mod.rs:203-222.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | **S2** | synthesize.rs:48/65-68/148/158 | Récursion `extends` (et champ auto-référentiel) sans garde ni id réservé → stack overflow sur métadonnée cyclique | Réserver l'id avant la récursion parent + garde de cycle |
| 2 | S3 | generic_template.rs:69/151-152 | `TypeId` non résolu laissé identité (défense asymétrique vs string/fn) → mauvaise layout | Noisy-fail symétrique `stdlib_metadata_id_drift` |
| 3 | S3 | register_methods.rs:75-99 | Drop d'overload décale les `MethodId` ; miscompile gardé seulement par abort-on-error | Slot placeholder pour préserver l'alignement |
| 4 | S4 | match_type_fold.rs:89-102 | Faux `match_not_exhaustive` si `TypeParam` non substitué | Dépend du S3 ; distinguer bug interne vs user |
| 5 | S4 | synthesize.rs:397-412 | Verdict handle lu sur la première occurrence d'un nom surchargé | `lookup_function_nth` avec le même compteur que `register_methods` |

**Aucun crash actif** : la synthèse est saine sur un `stdlib_meta.bin`
cohérent. Le travail est du durcissement noisy-fail (aligné sur le
`stdlib_metadata_id_drift` déjà en place pour string/function) plus la garde
de cycle sur la récursion d'héritage — la seule faille qui peut faire tomber
le compilateur plutôt que de miscompiler en silence.
