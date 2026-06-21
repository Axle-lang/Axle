# Audit — axle_codegen / optimization / attributs LLVM de paramètres (noalias, nonnull, dereferenceable)

**Thématique** : sûreté des attributs LLVM posés sur les paramètres et les
fonctions — `noalias` prouvé-ou-omis, `nonnull`, `noundef`, `dereferenceable`,
plus les intrinsics d'optimisation voisins (`assume`, `memcpy.inline`,
`lifetime`, métadonnées `!range` / `!nonnull`). Un `noalias` posé sans preuve
est un miscompile (UB) silencieux — la régression la plus coûteuse d'un
compilateur.

**Sévérité dominante** : S3 (le cœur sûreté est sain ; les findings portent
sur des lacunes de tests, des références de doc périmées, et un durcissement
de bord).

**Risque de régression des corrections** : très faible. Aucune correction
proposée ne change le comportement observable ni l'IR émise ; ce sont des
ajouts de tests, des corrections de commentaires, et un resserrement
défensif optionnel.

---

## Périmètre lu intégralement

- `optimization/attrs/mod.rs`, `attrs/fn_attrs.rs`, `attrs/inline_hint.rs`,
  `attrs/runtime_attrs.rs`
- `optimization/attrs/param_attrs/{mod,annotated,nullness}.rs` (le `aliasing.rs`
  cité par la consigne n'existe pas — le module `noalias` s'appelle `annotated.rs`)
- `optimization/intrinsics/{assume,memcpy_inline,lifetime}.rs`
- `optimization/metadata/{nonnull_md,range_md}.rs`
- `ctx/attr/{api,names}.rs`
- Côté sema (source de vérité des stamps) :
  `hir_analyses/param_abi_attrs.rs`, `hir_analyses/load_abi_attrs.rs`
- Croisements : `functions/declare.rs`, `hir_checks/ownership/flow/*`,
  `axle_hir/ty/classify.rs::is_nonnull_pointer`, modèle des globals
  (`axle_hir/program/type_def.rs`), samples
  `noalias_attr.axle` / `two_own_pointer_params.axle`.

---

## Verdict sûreté (le point n°1)

**Il n'y a PAS de `noalias` non prouvé.** La conception est conservatrice et
correcte. Je le détaille parce qu'une « correction » mal informée ici
casserait la sûreté ; voici pourquoi le `noalias` structurel tient :

`param_abi_attrs::run` (sema) ne stampe `noalias` que par OU de :
1. l'annotation source explicite `@noalias` (responsabilité de l'auteur,
   modèle `restrict` du C), et
2. la règle structurelle : paramètre **`own<T>`** ET **unique paramètre
   pointeur** de sa fonction (`pointer_params == 1 && ownership == Owned`).

Pour qu'un `noalias` LLVM sur un paramètre P soit faux, il faudrait que la
fonction accède, pendant l'appel, à la même mémoire via un pointeur **non
dérivé de P**. Les seules sources possibles sont :

- **un autre paramètre pointeur** — exclu par le comptage « unique pointeur » ;
  le `self` d'une méthode de classe régulière compte (il est dans
  `class_ptr_ids`), donc `self + 1 arg pointeur` ⇒ `pointer_params == 2` ⇒ pas
  de `noalias` structurel. Correct.
- **un global tenant un pointeur heap** — **impossible dans Axle** :
  `HirGlobal.init` est un `HirConstValue` (`Int/Float/Bool/Char/Str`)
  (`axle_hir/program/type_def.rs:132`). Aucun global ne peut contenir un
  pointeur heap aliasé. C'est le fait-clé qui ferme la voie d'aliasing par
  l'environnement.
- **un pointeur reconstitué depuis les champs de P** (`p.next`) — dérivé de P,
  donc compatible `noalias`.
- **récursion / cycles** (`walk(node.next)` où `node.next == node`) — la
  sémantique `noalias` est par cadre d'appel ; chaque cadre n'a qu'un pointeur
  vivant. Correct.

Le compteur `pointer_params` est cohérent avec le strip du `self` synthétique
des ctors de classe-handle dans `declare.rs::abi_param_slice` : le `self:
User(handle)` s'abaisse en `i64` (donc `param_lowers_to_pointer` le rejette,
il ne compte pas), et `effective_params` le retire ; le stamp voyage avec le
paramètre (pas par index), donc l'alignement slot LLVM ⇄ stamp est correct.

`nonnull` : posé uniquement sur les wrappers possédants/empruntés
(`HeapOwned/HeapShared/HeapWeak/Borrow/ArenaRef`, jamais `Nullable`). Le cas
`HeapWeak` est subtil mais **sain** : un `Weak<T>` garde le bloc vivant (weak
count ≥ 1) tant qu'il existe ; le pointeur brut reste valide et non-null, la
détection du dangling passant par `axle_weak_upgrade → Nullable<Shared<T>>`.
La charge utile peut être détruite, mais `nonnull` ne promet que la non-nullité
du pointeur, pas la lisibilité de la charge — et `dereferenceable` est
délibérément omis. Cohérent.

`dereferenceable(N)` : non émis (différé faute de `size_of(T)` au site). C'est
le choix sûr — un `dereferenceable` trop large serait UB.

---

## Findings

### 1. (S3) Les deux samples `noalias` affirment une couverture de test unitaire qui n'existe pas

**Le fait.** `tests/samples/compile_pass/functions/noalias_attr.axle:6-8` :

> « IR-level verification (the attribute landed on the right param slot) is
> asserted in the codegen unit tests. »

et `tests/samples/compile_pass/memory/two_own_pointer_params.axle:7-9` :

> « the attribute-absence itself is asserted in the codegen unit tests
> (`optimization::attrs::param_attrs::aliasing`). »

Or `annotated.rs` (le module `noalias`) **ne contient aucun module `#[cfg(test)]`**,
`nullness.rs` non plus, et il **n'existe aucun module `param_attrs::aliasing`**
(grep sur tout `axle_codegen` : seule `declare.rs` mentionne `annotated::apply`).
Le module a été renommé `annotated.rs` ; la référence `aliasing` est morte.

**Pourquoi c'est un risque.** Le seul attribut le plus miscompile-prone du
compilateur n'a **aucun test au niveau IR** vérifiant : (a) qu'un `own` lone
pointeur reçoit bien `noalias` sur le bon slot LLVM ; (b) qu'une fonction à
deux paramètres pointeurs ne le reçoit PAS ; (c) que l'annotation `@noalias`
explicite survit au multi-pointeur. Toute la garantie repose sur les tests
sema de `param_abi_attrs.rs` (bons) et sur deux samples « compile + run » qui
ne peuvent pas observer un attribut LLVM (un `noalias` faux n'échoue pas en
single-thread). Un futur refactor de `annotated::apply` (p.ex. une mauvaise
condition `is_pointer`, ou un décalage d'index) passerait tous les tests
verts. Les commentaires des samples mentent sur l'état réel (CONV-036 : la
recherche doit rendre la vérité ; CONV-031 : pas de référence périmée).

**Correction proposée (iso-sémantique).** Ajouter un module `#[cfg(test)]`
dans `annotated.rs` qui construit une fonction LLVM via inkwell (comme le fait
déjà `ctx/attr/api.rs` et `metadata/range_md.rs`), stampe `abi_attrs.noalias`
sur le `HirParameter`, appelle `apply`, puis assert sur `module.print_to_string()`
que `noalias` apparaît sur le slot attendu et **pas** sur un slot non-pointeur.
Symétriquement un test `nullness.rs` pour `nonnull`/`noundef`. Puis corriger
les deux commentaires de sample pour pointer le vrai chemin de test (ou
retirer la phrase si l'assertion reste côté sema). Aucun changement de
comportement.

---

### 2. (S3) `noundef` posé inconditionnellement sur tout paramètre — invariant correct mais non testé ni gardé au point d'émission

**Le fait.** `param_abi_attrs.rs::derive` (l.127-135) pose `noundef: true` pour
**tout** type, et `nullness.rs:37-39` l'applique à tout slot :

```rust
if p.abi_attrs.noundef {
    attr::api::add_param_enum(context, llvm_fn, i, attr::names::PARAM_NOUNDEF);
}
```

Le raisonnement (« Axle initialise tout paramètre au site d'appel, pas de
surface `mem::uninitialized` ») est correct aujourd'hui, mais c'est un
invariant **global du langage** posé en dur dans un booléen `true` littéral,
sans test le verrouillant et sans note d'invariant côté émission.

**Pourquoi c'est un risque (latent).** `noundef` sur un paramètre est UB si la
valeur passée est `undef`/`poison`. Le jour où une feature introduit une
valeur potentiellement non-initialisée (out-param, `union`, lecture d'un champ
non encore écrit passé par valeur, FFI renvoyant du padding), le `true`
inconditionnel deviendrait faux silencieusement. Aucun test ne casserait.

**Correction proposée (iso-sémantique).** Ne pas changer la valeur (elle est
juste aujourd'hui), mais (a) ajouter un test sema qui fige `derive(ty).noundef
== true` pour la matrice de types actuelle — il documente l'invariant et
forcera une revue consciente le jour où un type devra l'exclure ; (b) ajouter
une phrase d'invariant au `//!` de `nullness.rs` rappelant la condition
(« tout paramètre Axle est intégralement initialisé par l'appelant ») là où
l'attribut est réellement posé. Pur documentaire + test.

---

### 3. (S4) Surface API morte sous `#![allow(dead_code)]` global de module — `add_param_dereferenceable` jamais appelée

**Le fait.** `ctx/attr/api.rs:8` applique `#![allow(dead_code)]` à tout le
module, et `add_param_dereferenceable` (l.149-165) / `add_call_enum` /
`add_fn_string` (pour partie) restent inutilisées. Le commentaire (l.4-7) les
qualifie de « forward-compat surface ».

**Pourquoi c'est un risque (dette).** `dereferenceable` est précisément
l'attribut « différé faute de `size_of(T)` » mentionné dans `nullness.rs` et
`nonnull_md.rs`. Garder le poseur sans le câbler ni le tester laisse croire
qu'il est disponible/validé. Un `dereferenceable(N)` posé un jour avec un `N`
trop grand est UB ; le helper mérite, le jour de son câblage, un garde sur
`N <= size_of(T)` réel — pas seulement « il prend un u64 ». L'`allow` global
masque aussi un éventuel mort-code futur non intentionnel dans ce module.

**Correction proposée (iso-sémantique).** Soit (préféré) restreindre l'`allow`
au seul item réellement réservé (`#[allow(dead_code)] pub(...) fn
add_param_dereferenceable`) au lieu du module entier, pour que tout futur mort
inattendu resurgisse ; soit ajouter un test inkwell minimal vérifiant que
`add_param_dereferenceable(..., N)` produit bien `dereferenceable(N)` sur le
slot (verrouille le payload entier, distinct de l'enum nu). Aucun changement
de comportement.

---

### 4. (S4) `range_md::attach_int_range` : contrat « lo/hi tiennent dans la largeur » non gardé (doc-only)

**Le fait.** `range_md.rs:36-63` documente « Both `lo` and `hi` must fit in the
integer width … passing values that don't is a programming error (LLVM may
silently mis-attach) » puis fait `int_ty.const_int(lo, false)` /
`const_int(hi_exclusive, false)` sans vérifier. La voie publique
`attach_tag_range` garde correctement le cas de débordement de l'endpoint
(l.175-180, avec tests), mais `attach_int_range` reste appelable directement
avec un `(lo, hi)` débordant.

**Pourquoi c'est un risque (latent).** `const_int` tronque silencieusement ;
un `!range` tronqué est au mieux une optimisation manquée, au pire (endpoint
qui wrappe vers une plage vide) une plage « poison » repliant un `match` en
`unreachable` — exactement le miscompile que `attach_tag_range` documente et
évite. Les appelants actuels (`Bool`/`Char` via constantes de module,
`attach_tag_range`) sont sûrs, donc c'est latent, pas actif.

**Correction proposée (iso-sémantique).** Dans `attach_int_range`, no-op
défensif lorsque `bit_width < 64 && (lo >= 1<<bit_width || hi_exclusive >
1<<bit_width)` (même garde que `attach_tag_range`), au lieu de compter sur la
discipline des appelants. Comportement inchangé sur les appels valides
existants ; seuls les appels invalides (aujourd'hui inexistants) deviennent un
skip propre plutôt qu'une attache silencieusement fausse.

---

### 5. (S4) `lifetime.rs` : `lifetime.start`/`end` au sentinel `-1` toujours sûrs, mais l'absence de garde « l'alloca s'échappe » repose sur un invariant externe non énoncé

**Le fait.** `lifetime.rs` émet `lifetime.start/end(i64 -1, ptr)` pour chaque
alloca enregistrée, et `emit_end` à chaque sortie propre. Le `//!` couvre
bien le cas throw/unreachable (skip) et la limite « function-scoped, not
lexical ». Mais il n'énonce pas l'invariant de sûreté : un `lifetime.end` sur
un alloca dont l'adresse s'est **échappée** (retournée, stockée dans un objet
heap vivant) rendrait tout accès post-end UB.

**Pourquoi c'est un risque (latent).** Tant que `build_entry_alloca` ne
référence que des slots locaux non-échappants, c'est correct (et l'escape
analysis de sema décide justement de la promotion stack/heap). Mais le module
de *codegen* qui pose les marqueurs ne documente pas qu'il dépend de cet
invariant amont ; un futur usage de `build_entry_alloca` pour un slot dont
l'adresse fuit poserait un `lifetime.end` prématuré sans alerte.

**Correction proposée (iso-sémantique).** Ajouter au `//!` de `lifetime.rs`
une ligne d'invariant explicite : « ne s'applique qu'aux allocas dont
l'adresse ne s'échappe pas du cadre (garanti par l'escape analysis sema avant
codegen) ; un slot échappant ne doit jamais être enregistré ici ». Purement
documentaire — fige le contrat pour le lecteur et le prochain modifieur.

---

### 6. (S4) Incohérence de nommage doc : `mod.rs` de `param_attrs` décrit `annotated` comme « le `noalias` applier » mais la consigne/les samples l'appellent `aliasing`

**Le fait.** `param_attrs/mod.rs` est correct et clair (`annotated` = noalias,
`nullness` = nonnull/noundef). Le décalage vient de l'extérieur : la consigne
d'audit et les commentaires de sample (finding 1) parlent de `aliasing.rs`.
Le nom `annotated` est par ailleurs peu parlant : il décrit la *provenance*
(annotation) alors que le module pose aussi le `noalias` **structurel** (non
annoté). Un lecteur cherchant « où est posé noalias » ne trouvera pas par le
nom.

**Pourquoi c'est un risque (dette/lisibilité).** CONV-018 (1 fichier = 1
responsabilité, nommage par taxonomie du langage). `annotated` sous-décrit la
responsabilité réelle (`noalias`, annoté **ou** structurel).

**Correction proposée (iso-sémantique).** Option conservatrice : garder le
fichier mais corriger les *références externes* (finding 1) pour pointer
`annotated`. Option plus propre : renommer `annotated.rs` → `noalias.rs` (le
module pose un seul attribut, `noalias`), mettre à jour `mod.rs`,
`declare.rs:8/63` et les deux commentaires de sample dans le même commit.
Aucun changement de comportement.

---

## Ce qui est SAIN (à ne pas « corriger »)

- **Le `noalias` structurel est prouvé** : lone-`own`-pointer + globals
  const-only + sémantique par-cadre. Ne pas l'élargir (deux pointeurs, ou
  `Borrow`) sans une analyse d'aliasing par site d'appel.
- **`nonnull` sur `HeapWeak`** est correct (le pointeur weak reste valide ;
  seul l'upgrade peut rendre `null`, via `Nullable<Shared<T>>`).
- **`dereferenceable` non émis** : choix sûr, à conserver tant que `size_of(T)`
  fiable n'est pas exposé au site.
- **`runtime_attrs.rs`** : catalogue bien testé et raisonné — `returns_noalias`
  uniquement sur les vrais allocateurs (retour distinct par appel), `nofree`
  retiré de `free`/`refcount_decrement`/`arena_reset`, `willreturn` retiré de
  `mutex_lock`, `cold` sur tous les chemins throw/abort. Les `alloc-family`
  partitionnent correctement le graphe alloc/free. Solide.
- **`assume(base != null)`** (arena fast path) : gardé par le check « fits ULE »
  qui implique le chunk initialisé — le fait asserté est vrai, pas d'UB.
- **`memcpy_inline`** : longueur constante, `is_volatile=0`, `align` posé
  seulement si `> 1` ; le contrat « dst/src ne se chevauchent pas » est de la
  responsabilité de l'appelant (documenté). Correct.
- **`attach_tag_range`** : garde le débordement d'endpoint avec tests dédiés —
  exemplaire (c'est le modèle à appliquer au finding 4).
- **`ctx/attr/api.rs`** : `debug_assert!(kind != 0)` + no-op release sur kind
  inconnu — typo attrapée en CI, dégradation gracieuse en prod. Bon compromis.
- **Contrat « sema décide, codegen lit »** : strictement respecté — `annotated`
  et `nullness` sont de pures projections des booléens `abi_attrs`, aucune
  re-dérivation de fait depuis le shape HIR (CONV-001/004 OK).

---

## Tableau de synthèse priorisé

| # | Sévérité | Fichier(s) | Problème | Correction | Régression |
|---|----------|-----------|----------|------------|------------|
| 1 | S3 | `noalias_attr.axle:6`, `two_own_pointer_params.axle:7`, `annotated.rs`, `nullness.rs` | Couverture de test IR du `noalias`/`nonnull` affirmée mais inexistante ; réf. `param_attrs::aliasing` morte | Ajouter tests inkwell dans `annotated.rs`/`nullness.rs` ; corriger les commentaires des samples | Nulle (tests + doc) |
| 2 | S3 | `param_abi_attrs.rs:127`, `nullness.rs:37` | `noundef: true` inconditionnel = invariant langage non testé/non gardé | Test sema figeant la matrice `noundef` + note d'invariant au site d'émission | Nulle |
| 3 | S4 | `ctx/attr/api.rs:8,149` | `#![allow(dead_code)]` module-large ; `add_param_dereferenceable` non câblée/non testée | Restreindre l'`allow` à l'item ; test du payload `dereferenceable(N)` | Nulle |
| 4 | S4 | `range_md.rs:36` | `attach_int_range` : contrat lo/hi dans la largeur non gardé (latent) | No-op défensif sur débordement (même garde que `attach_tag_range`) | Nulle (appels valides inchangés) |
| 5 | S4 | `lifetime.rs` (`//!`) | Invariant « alloca non-échappante » non énoncé au point de pose des marqueurs | Ajouter la ligne d'invariant au `//!` | Nulle (doc) |
| 6 | S4 | `param_attrs/annotated.rs`, `mod.rs`, `declare.rs`, samples | Nom `annotated` sous-décrit la responsabilité (`noalias`) ; réfs externes périmées | Corriger réfs (mini) ou renommer `annotated.rs` → `noalias.rs` | Nulle |

**Aucun S1 / S2.** Le cœur sûreté (noalias prouvé-ou-omis, nonnull, absence de
dereferenceable spéculatif) est correct. Les six findings sont de la dette de
test et de documentation, plus deux durcissements défensifs latents.
