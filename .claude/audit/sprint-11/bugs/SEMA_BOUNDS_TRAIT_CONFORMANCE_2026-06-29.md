# Bugs — Bounds & conformance trait

**Date:** 2026-06-29
**Lens:** BUG HUNT — inférence de bornes génériques & conformance de trait. On
cherche ce qui *miscompile* ou *défait une garantie sémantique vérifiée* :
contrats `throws` de trait jamais comparés, complétude de la satisfaction de
borne, terminaison de l'inférence, conformance d'un membre manquant,
diamant/héritage, et — la cible la plus dangereuse — un impl non-conforme
accepté qui laisse un trou de vtable / un dispatch ABI-faux.

Périmètre lu intégralement :
- `crates/axle_sema/src/hir_builder/bounds/{mod,infer,propagate}.rs`
- `crates/axle_sema/src/hir_checks/trait_conformance.rs`
- adjacents indispensables au verdict :
  `hir_builder/stdlib_class/instantiate/bounds.rs`,
  `hir_builder/expr/dispatch/calls/trait_dispatch.rs`,
  `hir_checks/exception_check.rs`,
  `hir_analyses/{trait_vtables,may_throw,call_effects}.rs`,
  `axle_hir/src/program/queries.rs`,
  `axle_hir/src/program/type_def.rs`.
- doc de contexte : `.claude/docs/sema/typing/traits-and-generics.md`,
  `.claude/docs/sema/typing/bounds-analysis.md` (référencée par la doc index).

---

## Résumé

Avertissement de périmètre d'abord : le dossier
`hir_builder/bounds/*` n'est **pas** l'inférence de bornes *génériques* ; c'est
l'inférence de bornes d'**index de tableau** (`IntRange`, `BoundsScope`,
`check_index_access`). La vraie « bound-satisfaction » générique vit dans
`stdlib_class/instantiate/bounds.rs` (E0601) et s'appuie sur la conformance.
Les trois fichiers `bounds/*` ont été audités : ils sont défensifs et corrects
(tout overflow `checked_*`, dégradation systématique vers `unknown`/`Checked`,
aucun `.unwrap()` hors test, aucun `panic!`). **Aucun bug fatal dans `bounds/*`.**
Ils recoupent des audits sprint-11 antérieurs (cf. §Doublons) — je ne les
re-dérive pas.

Le cœur des trouvailles est dans la **conformance de trait** et la chaîne
qu'elle alimente (call-site, vtables, exception-check). Verdict global :

| Sév. | Trouvaille | Impact |
|---|---|---|
| 🟠 S2 | Le contrat `throws` d'un trait est **mort** : ni vérifié sur l'impl (`signature_matches` ignore `contract.throws`), ni propagé au call-site (`callee_fid` → `None` pour `TraitMethod`). | Non-silence des exceptions checked défaite sur tout appel trait-typé. |
| 🟠 S2 | `resolve_in_trait_closure` (call-site) réintroduit le cap par compteur de profondeur que `queries.rs` documente explicitement comme faux pour une *wide closure*. | E0030 spurieux sur un appel valide → programme correct rejeté. |
| 🟠 S2 | Une sous-classe qui hérite un trait via la chaîne de base n'est **jamais** re-vérifiée, et aucun check de signature d'override n'existe. | Override incompatible non capté → ligne de vtable empoisonnée → miscompile. |
| 🟠 S2 | `signature_matches` accepte une méthode **statique** comme satisfaisant un contrat de méthode d'instance (`skip = 0`). | Row de vtable vers une fn sans `self` ; le dispatch préfixe le receiver → mismatch ABI/arité → miscompile. |
| 🟡 S3 | Deux `resolve_class_method` quasi-dupliqués (conformance vs vtables) avec un matching de nom subtilement différent (suffixe FFI). | Canal de drift latent entre conformance et build de vtable. |
| 🟡 S3 | `class_satisfies_trait` (check de borne structurelle) hérite l'aveuglement `throws` de BUG-1. | Latent tant que l'appel d'une méthode de borne via un type-param est E0015 (non câblé). |

Aucun S1 (crash compilateur / corruption mémoire). Le runtime reste sûr :
`may_throw::compute` taint conservativement toute fonction contenant un appel
`TraitMethod` (`unresolvable = true`, may_throw.rs:294-300), donc le poll de
déroulement post-appel est bien émis et le cleanup tourne — les trous
ci-dessous sont des défaites de garanties **statiques** (attestation,
acceptation, dispatch typé), pas des use-after-free.

---

## Findings

### [S2-001] Le contrat `throws` d'un trait n'est comparé nulle part (gap rapporté)

**Fichiers :**
- `crates/axle_sema/src/hir_checks/trait_conformance.rs:207-227` (`signature_matches`)
- `crates/axle_sema/src/hir_checks/exception_check.rs:264-285` (`callee_fid`)
- `crates/axle_sema/src/hir_builder/expr/dispatch/calls/trait_dispatch.rs:81-93`

Le champ `HirTraitMethod.throws: Vec<HirType>` existe
(`axle_hir/src/program/type_def.rs:110`), est **peuplé** par le lowering
(`hir_builder/type_def/trait_def.rs:43-48`, `lower_contract_method`) et
sérialisé en métadonnée (`HirTraitMethodExport.throws`,
`stdlib_metadata/types.rs:213`). Pourtant il est lu par **aucun checker** :

1. **Côté impl.** `signature_matches` ne compare que l'arité, les types des
   paramètres user, et le type de retour (lignes 215-226). `contract.throws`
   n'est jamais consulté. Donc une classe peut conformer à un trait avec une
   méthode qui déclare/lance des exceptions checked **absentes** du contrat —
   aucun E0029.

2. **Côté call-site.** `callee_fid` retourne `None` pour
   `HirCallTarget::TraitMethod` (exception_check.rs:279), donc
   `check_callee_throws` (le check de couverture qui impose « le caller doit
   catcher ou re-déclarer dans son `!` set ») **ne tourne jamais** sur un appel
   trait-typé. Le commentaire (lignes 275-278) prétend que la clause throws
   « est l'union sur les implémenteurs, résolue quand la table de dispatch
   arrive » — mais **cette passe n'existe pas** : `grep` sur
   `hir_analyses/` + `hir_passes/` pour « union over implementors » /
   « implementor.*throw » est vide. Aucune passe ne calcule l'union ni ne
   reporte le `contract.throws` sur le site d'appel.

**Conséquence.** Pour `fn use(r : Reader) { r.read() }` où
`Reader.read() ! IOException`, la fonction `use` n'est **pas** tenue de
déclarer `! IOException` ni de catcher. L'exception checked se propage en
silence — exactement ce que le modèle « non-silence TOTALE : tout throw
attesté » interdit (cf. modèle d'erreur `!`/`?`/`catch`). Le contrat `throws`
du trait est purement décoratif.

**Fix minimal (deux temps, indépendants) :**
- `signature_matches` : ajouter une comparaison de couverture
  `contract.throws ⊇ (throws de l'impl restreints au checked)` — un impl ne
  peut lancer *plus* que le contrat. Émettre E0029 (ou un E0xxx dédié
  « impl throws beyond contract ») sur violation.
- `callee_fid`/exception-check : pour `TraitMethod { trait_id, method_index }`,
  résoudre `program.type_def(trait_id)` → `methods[method_index].throws` et
  passer cette liste à un `check_thrown_set` partagé avec
  `check_callee_throws`. C'est le minimum « sema decides » : le contrat du
  trait, pas l'union des impl, suffit à attester côté caller (les impl sont
  déjà bornés par le premier fix).

---

### [S2-002] `resolve_in_trait_closure` réintroduit le cap par compteur que `queries.rs` interdit

**Fichier :** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/trait_dispatch.rs:104-129`

`resolve_in_trait_closure` parcourt la fermeture `extends` en BFS avec **à la
fois** un visited-set `seen` (suffisant pour la terminaison sur graphe
cyclique) **et** un compteur `depth` :

```
if depth > axle_common::limits::MAX_INHERITANCE_DEPTH || !seen.insert(iface_id) {
    continue;
}
depth += 1;
```

Le compteur `depth` ne compte pas la profondeur réelle (BFS, incrémenté à
chaque pop) : il **tronque** le nombre total de traits visités à
`MAX_INHERITANCE_DEPTH`. Or `queries.rs:285-312` et `314-349`
(`trait_chain_reaches` et `collect_trait_closure`) documentent *explicitement*
que ce pattern est faux :

> « A depth counter would diverge on a *wide* closure (`trait I : A, B, C, …`
> with >`MAX_INHERITANCE_DEPTH` parents), abandoning it mid-way; the
> visited-set is complete and still terminates on a cyclic graph. »

Les deux fonctions canoniques utilisent donc **uniquement** le visited-set.
`resolve_in_trait_closure` est le troisième marcheur de fermeture de trait et
il n'a pas été aligné.

**Conséquence.** Pour un trait dont la fermeture `extends` contient plus de
`MAX_INHERITANCE_DEPTH` traits (forme *wide*, peu profonde), une méthode
déclarée sur un super-trait visité tardivement n'est **pas trouvée** → E0030
« method not in trait contract » sur un appel pourtant valide. Divergence
directe avec la conformance : `trait_conformance::check` (via
`collect_trait_closure`, non cappé) *garantit* que le corps existe, et
`trait_vtables` (non cappé) *construit* la ligne — mais le call-site refuse de
trouver le slot. C'est exactement la classe de bug que le test
`test_wide_trait_closure_is_fully_checked` (trait_conformance.rs:386-416)
verrouille… mais seulement pour la conformance, pas pour ce résolveur.

Échoue-en-sûreté (rejette, ne miscompile pas), d'où S2 et non S1 ; reste un
programme correct rejeté + une incohérence entre marcheurs que le dépôt a
explicitement décidé de proscrire.

**Fix minimal :** supprimer le compteur `depth` et toute la condition
associée ; ne garder que `!seen.insert(iface_id)` comme garde de cycle —
copie exacte de la conclusion de `queries.rs`. (Idéalement : faire transiter
ce résolveur par un helper partagé avec `collect_trait_closure` pour que la
divergence soit non-représentable, cf. S3-001.)

---

### [S2-003] La conformance ne re-vérifie pas un trait hérité via la classe de base ; aucun check d'override

**Fichiers :**
- `crates/axle_sema/src/hir_checks/trait_conformance.rs:23-71` (`check`)
- `crates/axle_sema/src/hir_analyses/trait_vtables.rs:53-105`

`check` itère `program.types` et, pour chaque `Class`, ne lit que le champ
`traits` **propre** à cette classe (ligne 65 `for &i in traits`, où `traits`
est déstructuré du `def` courant). Les traits hérités via la chaîne de base ne
sont pas réintroduits. Et `grep override|E0027|E0028 …` confirme : **aucun
check de compatibilité de signature d'override n'existe** dans `hir_checks/`
ni dans `type_def/`.

Scénario :
- `A implements Reader`, `Reader.read() : i32`, `A.read() : i32` → conforme (A
  est vérifié, `A.traits = [Reader]`).
- `B : A` avec `B.traits = []`, et `B` **override** `read() : i64` (retour
  incompatible).
- `check` pour `B` : `traits` vide → `ifaces` vide → **B n'est jamais vérifié
  contre Reader**. Aucun E0029.
- `trait_vtables::run` : `implemented_traits(B)` parcourt `base_chain(B)=[B,A]`,
  voit `A.traits=[Reader]`, construit la ligne `(Reader, B)`.
  `resolve_class_method(B, "read")` parcourt la chaîne de base et le `find`
  retourne le `read` **le plus dérivé** → `B.read : i64`.

Un appel `r.read()` (`r : Reader`) sur une instance de `B` : le caller voit le
retour `i32` du contrat, le dispatch exécute `B.read` qui retourne `i64` →
**mismatch de type de retour / ABI → miscompile** (lecture de registre/slot
faux). C'est le pire drift d'un compilateur : IR corrompu sans diagnostic.

(à confirmer) : que la surface autorise effectivement un override de méthode
de trait héritée avec une signature incompatible jusqu'au lowering HIR
(c.-à-d. qu'aucun check amont ne le coupe). Mécaniquement, le trou de
conformance + le choix « most-derived » de `trait_vtables` sont tous deux
réels et alignés pour empoisonner la ligne.

**Fix minimal :** dans `check`, pour chaque classe, collecter les traits sur
toute la `base_chain` (comme `trait_vtables::implemented_traits`) avant de
boucler `check_class_against_trait`. Cela force la re-vérification de
`signature_matches` sur le corps **le plus dérivé** que `resolve_class_method`
sélectionnera — exactement le corps que la vtable utilisera, donc les deux
restent ABI-identiques. Bonus : factoriser « ensemble des traits implémentés »
en un seul helper partagé conformance/vtables.

---

### [S2-004] Une méthode statique satisfait un contrat de méthode d'instance

**Fichiers :**
- `crates/axle_sema/src/hir_checks/trait_conformance.rs:207-214` (`signature_matches`)
- `crates/axle_sema/src/hir_analyses/trait_vtables.rs:86-104` (resolve par nom seul)
- `crates/axle_sema/src/hir_builder/expr/dispatch/calls/trait_dispatch.rs:80`

`signature_matches` calcule le nombre de slots `self` à sauter selon
`func.kind.is_static_method()` :

```
let skip = if func.kind.is_static_method() { 0 } else { SELF_PARAM_SLOTS };
```

Une méthode **statique** (sans receiver) est donc comparée en sautant 0 slot ;
si ses paramètres user et son retour matchent le contrat, elle **conforme**.
Mais un contrat de trait est toujours une méthode d'instance, dispatchée par
RTTI sur un receiver. `trait_vtables::resolve_class_method` résout **par nom
seul** (aucun filtre statique/instance) et `find` prend la première méthode du
nom → potentiellement la statique → la ligne de vtable pointe vers une fn sans
`self`. Au call-site, `trait_method_call` préfixe le receiver
(`std::iter::once(receiver).chain(user_args)`, trait_dispatch.rs:80). Résultat :
la fn statique reçoit `user_args + 1` arguments alors qu'elle n'en attend que
`user_args` → **mismatch d'arité/ABI → miscompile** (le 1er user-arg lit le
pointeur receiver, etc.).

Le fait que la branche `is_static_method()` soit explicitement codée montre
que le cas « la méthode résolue est statique » a été anticipé — mais la
décision correcte pour la conformance d'un trait est de **rejeter** une
statique comme implémenteur, pas de la comparer avec indulgence.

(à confirmer) : qu'une classe puisse écrire `implements I` et ne fournir
qu'une méthode *statique* du nom du contrat (sans homonyme d'instance) jusqu'au
HIR. Le chemin de code est vivant ; la reachability dépend de la surface.

**Fix minimal :** dans `signature_matches`, si `func.kind.is_static_method()`,
retourner `false` (une statique ne peut jamais honorer un contrat de méthode
d'instance) au lieu de poser `skip = 0`. Aligner `trait_vtables` pour ignorer
les méthodes statiques dans la résolution de ligne (cohérence avec la
conformance).

---

### [S3-001] Deux `resolve_class_method` quasi-dupliqués, matching de nom divergent

**Fichiers :**
- `crates/axle_sema/src/hir_checks/trait_conformance.rs:166-190` (nom simple seul)
- `crates/axle_sema/src/hir_analyses/trait_vtables.rs:86-120` (nom simple **ou** suffixe FFI)

La conformance résout via `simple_method_name(f) == method` uniquement, alors
que la vtable utilise `method_name_matches` qui matche *aussi* le suffixe du
symbole de lien FFI (`method_symbol_suffix`). Les deux sont corrects dans leur
périmètre actuel uniquement parce que la conformance **skippe** les classes
stdlib synthétisées (`is_synthesized_stdlib_class`, lignes 43-45) — donc ne
rencontre jamais une méthode native-mangled. Mais ce sont deux helpers
near-duplicate avec une règle de nommage subtilement différente : si un futur
changement fait voir une classe synthétisée à la conformance, les deux
divergeront (l'un trouve le corps, l'autre non → E0026 fantôme vs ligne de
vtable existante). Le dépôt a précisément posé le principe « funnel both
through one function » pour `collect_trait_closure` (queries.rs:314-326) ;
`resolve_class_method` mérite le même traitement.

**Fix :** extraire un unique `resolve_class_method` (slice-based, avec le
matching FFI-suffix) dans `axle_hir::program::queries` et le partager entre
conformance et vtables — même logique anti-drift que la fermeture de trait.

---

### [S3-002] `class_satisfies_trait` (check de borne structurelle) hérite l'aveuglement `throws`

**Fichiers :**
- `crates/axle_sema/src/hir_checks/trait_conformance.rs:133-152` (`class_satisfies_trait`)
- `crates/axle_sema/src/hir_builder/stdlib_class/instantiate/bounds.rs:52-54`

La satisfaction structurelle de borne (`<T : Trait>` accepté par forme, voie 3
de `bounds.rs::verify`) réutilise `signature_matches` via
`class_satisfies_trait`. Elle hérite donc du gap S2-001 : un argument dont la
classe a les méthodes du trait *mais lance plus que le contrat* satisfait quand
même la borne. Impact faible **aujourd'hui** car appeler la méthode de borne
*à travers* le type-paramètre est E0015 (non câblé, cf.
`traits-and-generics.md` §Bounds). Mais le jour où le receiver type-param sera
câblé, cette voie acceptera un implémenteur sur-lançant sans attestation. À
corriger en même temps que S2-001 (le fix de `signature_matches` couvre les
deux puisque la voie structurelle l'appelle).

---

## Doublons

- **`hir_builder/bounds/{mod,infer,propagate}.rs`** : c'est l'inférence de
  bornes d'**index** (pas générique). Recoupe les audits sprint-11
  `SEMA_TYPES_BOUNDS_ASSIGNABILITY_2026-06-29.md` et
  `SEMA_ANALYSES_STAMPED_FACTS_2026-06-29.md` (qui couvrent
  `BoundsCheckPolicy` / faits stampés). Audité ici sous l'angle crash/overflow
  uniquement : **RAS** (tout `checked_*`, dégradation `unknown`/`Checked`
  systématique, pas d'`unwrap`/`panic` hors test). Non re-détaillé pour ne pas
  re-dériver.
- **`exception_check.rs`** : recoupe `SEMA_EXCEPTION_ASYNC_CHECKS_2026-06-29.md`.
  Ici on ne touche QUE l'angle conformance-de-trait (le trou `callee_fid` →
  `None` pour `TraitMethod`, S2-001), pas le reste du checker d'exceptions déjà
  couvert.
- **`trait_vtables.rs` / `may_throw.rs`** : lus comme contexte de corroboration
  (pourquoi le runtime reste sûr, pourquoi la ligne de vtable est empoisonnée),
  pas comme cible primaire. Le verdict « runtime sûr » s'appuie sur may_throw
  conservatif (lignes 294-300).

Aucune trouvaille de ce rapport ne duplique un bug déjà listé dans les 30
audits antérieurs : le lens « contrat `throws` de trait + complétude de la
fermeture au call-site + conformance d'override hérité » est net-new.

---

## Synthèse priorisée

1. **S2-001 — `throws` de trait mort (impl + call-site).** Le plus structurant :
   défait la non-silence des exceptions checked sur *tout* appel trait-typé,
   et la passe « union sur implémenteurs » promise par le commentaire n'existe
   pas. Fix en deux temps (borner l'impl dans `signature_matches` ; lire
   `contract.throws` au call-site via `callee_fid`).
2. **S2-003 — trait hérité non re-vérifié + zéro check d'override.** Plus
   dangereux mécaniquement (miscompile par ligne de vtable empoisonnée), mais
   gated par la reachability d'un override incompatible (à confirmer). Fix :
   collecter les traits sur toute la `base_chain` dans `check`.
3. **S2-004 — méthode statique conformante.** Miscompile par mismatch d'arité ;
   reachability à confirmer côté surface. Fix d'une ligne : `is_static_method()`
   ⇒ `false` dans `signature_matches`.
4. **S2-002 — cap de fermeture au call-site.** Échoue-en-sûreté (rejet d'un
   programme valide) mais c'est un anti-pattern que le dépôt a explicitement
   proscrit ; fix trivial (supprimer le compteur `depth`, garder le
   visited-set).
5. **S3-001 / S3-002 — drift latents** : unifier les deux `resolve_class_method`
   et propager le fix `throws` à la voie de borne structurelle. À traiter avec
   leurs S2 respectifs.

Fil conducteur : trois marcheurs de « ce qu'une classe doit/peut fournir pour
un trait » (conformance, vtables, call-site) qui ne partagent ni leur
résolution de méthode ni leur fermeture de trait, et un champ de contrat
(`throws`) peuplé mais lu par personne. Le remède de fond est l'unification —
exactement le principe « funnel both through one function » que `queries.rs`
applique déjà à `collect_trait_closure` et que ces trois chemins n'ont pas
encore adopté.

---

## Statut 2026-07-04

Le delta trait/génériques (**commit `25fc8c51`**, 2026-06-30, + refactors
`ba2c1040`/`f108a7d7`) a refermé quatre des six trouvailles. Un fix de la
cinquième a été **tenté cette passe puis reverté** — c'est le cœur de ce refresh.

- **S2-002 — cap de fermeture au call-site → RÉSOLU** (`25fc8c51`).
  `resolve_in_trait_closure` (`crates/axle_sema/src/hir_builder/expr/dispatch/calls/trait_dispatch.rs:102-125`)
  ne garde plus qu'un visited-set (`seen.insert`) ; le compteur `depth` et la borne
  `MAX_INHERITANCE_DEPTH` ont disparu. Aligné sur `collect_trait_closure`/`trait_chain_reaches`
  (doc-comment `:97-101`). Une fermeture *wide* n'est plus tronquée → plus d'E0030 spurieux.

- **S2-003 — trait hérité non re-vérifié + zéro check d'override → RÉSOLU** (`25fc8c51`).
  `check` itère désormais `program.implemented_trait_closure(*id)` sur **toute la base chain**
  (`crates/axle_sema/src/hir_checks/trait_conformance.rs:73-75`), la même requête partagée que le
  build de vtable — donc un override incompatible d'un contrat hérité est re-vérifié par
  `signature_matches` sur le corps le-plus-dérivé que la vtable sélectionnera. Ligne de vtable et
  conformance restent ABI-identiques.

- **S2-004 — méthode statique conformante → RÉSOLU** (`25fc8c51`).
  `signature_matches` retourne `false` d'entrée si `func.kind.is_static_method()`
  (`trait_conformance.rs:260-262`) au lieu de poser `skip = 0`. Une statique ne peut plus honorer un
  contrat de méthode d'instance.

- **S3-001 — deux `resolve_class_method` divergents → RÉSOLU** (`ba2c1040`/`f108a7d7`).
  La conformance passe par le résolveur canonique partagé `HirProgram::resolve_class_method_fid`
  (`trait_conformance.rs:220-228`, thin wrapper) ; les deux scans de conformance ont été dédupliqués
  derrière un unique `class_conforms` (`:151-172`). Plus de canal de drift name-form.

- **S2-001 (moitié call-site) — `throws` de trait lu au site d'appel → RÉSOLU** (`25fc8c51`).
  L'appel `TraitMethod` route maintenant vers `check_trait_method_throws`
  (`crates/axle_sema/src/hir_checks/exception_check.rs:104-109,175-194`), qui lit
  `contract.throws` du trait et le passe au `check_throws_set` partagé avec le chemin direct. La
  non-silence des exceptions checked tient donc côté caller pour un appel trait-typé.

- **S2-001 (moitié impl-side) + S3-002 (throws-coverage structurelle) → DIFFÉRÉ.**
  C'est la valeur clé de ce refresh. État actuel vérifié : `signature_matches`
  (`trait_conformance.rs:249-278`) **ne compare toujours pas** `contract.throws` ; `class_conforms`
  (`:165`) hérite cette cécité pour la conformance structurelle de borne (S3-002). Un impl peut donc
  déclarer/lancer *plus* d'exceptions checked que le contrat sans E0029.

  **Un fix a été tenté cette passe puis REVERTÉ.** Le helper ajouté imposait
  `impl.throws ⊆ contract.throws` (couverture : un impl ne peut lancer plus que le contrat). Il
  produisait un **FAUX POSITIF cassant toute la stdlib** (`Closeable`, `io`, `concurrent`) : tout impl
  de `close()`/lecteur/etc. était rejeté comme sur-lançant alors qu'il respecte le contrat.

  **Cause racine.** Le trait stdlib est *synthétisé* depuis `stdlib_meta.bin`, et son `throws` est
  reconstruit par `resolve_throws_names`
  (`crates/axle_sema/src/hir_builder/stdlib_class/type_ref.rs:137-162`), qui résout chaque nom
  d'exception par *nom court* (`resolve_user_type(short)` / `synthesize`). Le `TypeId` d'`IOException`
  ainsi obtenu pour le **contrat** n'est **pas** celui que l'**impl** résout par son propre chemin —
  deux synthèses indépendantes du même nom produisent deux `TypeId` distincts. La comparaison
  `impl.throws ⊆ contract.throws` **par `TypeId`** échoue donc alors que les **noms coïncident**. (Le
  chemin call-site S2-001 ne souffre pas de ça : `check_throws_set` compare via la `base`-id-chain +
  la classification checked par *nom*, pas par égalité de `TypeId` brut.)

  **Prérequis avant re-tentative :** canonicaliser les `TypeId` d'exceptions synthétisés (une seule
  entrée de type-table par nom d'exception stdlib, réutilisée par contrat ET impl), **ou** faire la
  comparaison de couverture par **nom + subclass-par-nom** (mêmes primitives que
  `thrown_name_chain`/`is_covered_chain` dans `exception_check.rs`) plutôt que par `TypeId`. Tant que
  l'un des deux n'est pas en place, ré-activer le helper re-casse la stdlib. Corps de S2-001 et S3-002
  conservés.

**Verdict refresh :** S2-002/S2-003/S2-004/S3-001 RÉSOLUS ; S2-001 résolu côté call-site, **DIFFÉRÉ
côté impl-side** ; S3-002 DIFFÉRÉ (couplé au fix impl-side de S2-001). Rapport conservé.
