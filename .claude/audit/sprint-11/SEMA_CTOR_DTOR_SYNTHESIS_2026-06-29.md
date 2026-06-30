# Sema — Constructor & Destructor Synthesis Audit

**Date:** 2026-06-29

**Scope (lus intégralement) :**
- `crates/axle_sema/src/hir_builder/function/mod.rs` (546 l. ; prod ~260, tests dès 261)
- `crates/axle_sema/src/hir_builder/function/builder.rs` (365 l. ; pas de module de test)
- `crates/axle_sema/src/hir_builder/function/lower_param.rs` (72 l.)
- `crates/axle_sema/src/hir_builder/synth_dtor.rs` (538 l. ; prod ~358, tests dès 359)
- `crates/axle_sema/src/hir_builder/synthesis.rs` (364 l. ; pas de module de test)

**Contexte croisé consulté :** `.claude/docs/memory/runtime/destructors.md` ;
`crates/axle_sema/src/hir_passes/drop_insertion/mod.rs` (skip dtor l.171) ;
`crates/axle_sema/src/hir_analyses/ctor_init.rs` + `zero_init.rs` (stamp
`ctor_inits_all`, hors périmètre de fichiers mais référencé) ;
`crates/axle_hir/src/naming.rs` (`ctor_of` l.40, `dtor_of` l.64,
`SELF_PARAM_NAME` l.98).

---

## Résumé

| Sévérité | Nombre |
|---|---|
| S1 (crash / mémoire / double-free / miscompile) | 0 |
| S2 (logique / fuite / invariant non vérifié / drift doc) | 3 |
| S3 (convention / dette / dup / algo) | 4 |
| S4 (naming / idiome / clarification) | 1 |

**Verdict global : sain sur le risque n°1 (double-free).** La logique de
destruction synthétisée est correcte sur les deux points sensibles :
l'**ordre de drop est bien l'inverse de l'init** (`build_body`,
`synth_dtor.rs:278` — `owned.iter().rev()`), et le **layout aplati
base-first n'entraîne aucun chaînage base→dérivé** (un seul dtor, le plus
dérivé, libère tout — `synth_dtor.rs:236-244`, invariant documenté et
cohérent avec `destructors.md:21-24`). CONV-026 (`..Default::default()`),
CONV-021/023 (zéro unwrap/panic en prod), CONV-024 (spans réels) sont
respectés. Les trois S2 portent sur des **fuites silencieuses** ou des
**invariants de non-nullité non prouvés localement**, pas sur des
double-free.

---

## Findings

### [S2-001] Fuite silencieuse : un dtor explicite n'auto-libère PAS les champs heap possédés — et `destructors.md` affirme le contraire
**Fichiers :** `synth_dtor.rs:26-28`, `synth_dtor.rs:234` ;
`hir_passes/drop_insertion/mod.rs:167-173` ; doc `destructors.md:7`.

`synth_dtor::run` saute toute classe ayant un destructeur explicite
(`plan_for_class` → `if explicit.contains(&tid) { return None; }`,
`synth_dtor.rs:234`). En parallèle, `drop_insertion` **saute entièrement
les fonctions de kind `Destructor`** :

```
// drop_insertion/mod.rs:171
if matches!(f.kind, HirFunctionKind::Destructor { .. }) { continue; }
```

Conséquence nette : une classe qui déclare `drop() { … }` **et** possède
un champ heap (`T[]`, `Shared<U>`, `HeapOwned<U>`, `Weak<U>`) ne voit
**aucune** libération de ces champs synthétisée — ni par `synth_dtor`
(sauté car explicite) ni par `drop_insertion` (sauté car dtor). Le module
`synth_dtor.rs:26-28` assume cette intention (« the explicit body owns its
cleanup »), mais **`destructors.md:7` affirme l'inverse** :

> « `drop()` takes no parameters; the synthesised per-field cleanup is
> appended after the user body. »

Aucun passage du périmètre (ni ailleurs dans `axle_sema/src`, recherche
`per-field cleanup` / `after the user body` → uniquement le commentaire de
`synth_dtor.rs:73`) n'append de cleanup de champ au corps d'un dtor
explicite. Donc soit (a) c'est un **drift de doc** (CONV-035) — la doc
décrit un comportement inexistant ; soit (b), pour l'utilisateur qui se
fie à la doc, c'est une **fuite garantie** de chaque champ heap possédé,
sans aucun diagnostic sema l'avertissant qu'il doit libérer manuellement.
Dans les deux cas : action requise.

**FIX :** trancher l'intention et l'aligner.
- Si l'intention est « explicit owns all » (cohérent avec `synth_dtor`) :
  corriger `destructors.md:7` (supprimer « the synthesised per-field
  cleanup is appended after the user body ») **et** envisager un
  diagnostic sema (warning/E0xxx) quand un `drop()` explicite laisse un
  champ heap possédé non libéré dans son corps — sinon fuite muette.
- Si l'intention est « append after user body » (cohérent avec la doc) :
  `synth_dtor` doit, pour une classe à dtor explicite, **append** ses
  `field_cleanup_stmt` après le corps utilisateur (et non `return None`).
  Attention double-free alors : il faut soustraire les champs déjà
  libérés à la main dans `drop()`.

---

### [S2-002] `DropObject { nullable: false }` repose sur un invariant « champ jamais null » non prouvé localement ; incohérent avec le chemin `DropObject(None)→Free` (null-safe)
**Fichier :** `synth_dtor.rs:334-346` (et le commentaire `:334-337`).

Pour un champ `HeapOwned<T>` dont la classe `T` a un destructeur, le
cleanup émis est :

```rust
FieldCleanup::DropObject(Some(class)) => HirStmt::new(
    HirStmtKind::DropOwnedObject { class_id: Some(*class), ptr: field_expr, nullable: false },
    span,
)
```

Le commentaire justifie `nullable: false` par « a `ctor_init`-checked
field is never null ». Or `ctor_init` ne **force** pas l'initialisation —
il **stampe** `ctor_inits_all` (`hir_analyses/ctor_init.rs`), et quand ce
flag est `false`, `zero_init` (`hir_analyses/zero_init.rs`) **zéro-initialise
l'objet entier**. Un champ `HeapOwned<T>` non écrit par le constructeur
vaut donc `null` à la destruction normale → `DropObject` sans garde de
nullité (`nullable:false`) → appel de `<T>::__dtor(null)` → **déréférence
nulle / segfault potentiel** (S1 si réalisable).

Incohérence interne renforçant le doute : le frère `DropObject(None)`
émet `HirStmtKind::Free(field_expr)` (`synth_dtor.rs:338`), qui est
**null-safe** (`libc::free(NULL)` no-op). Pourquoi le chemin POD tolère
le null et le chemin « avec dtor » non ?

**(à confirmer)** : il faut vérifier qu'un champ `own`/`HeapOwned<T>`
avec dtor est **toujours** écrit par le constructeur (un E0xxx « field
must be initialised » côté checks, hors périmètre). Si ce n'est PAS
garanti, `nullable:false` est un null-deref latent.
**FIX :** soit prouver/documenter l'invariant en citant le check qui
force l'init (et non `ctor_init` qui ne force rien), soit passer
`nullable: true` par cohérence avec le chemin `Free` null-safe.

---

### [S2-003] Garde défensive « fuyante » dans `builder.rs` : un template Method/Ctor/Dtor sans `with_self` mais avec params utilisateur lie `self` au premier param utilisateur
**Fichier :** `builder.rs:318-336`.

```rust
let self_param_alloc_id = params.first().map(|p| p.id);
let kind = match (kind_template, self_param_alloc_id) {
    …
    (KindTemplate::Method(class), Some(self_param)) => HirFunctionKind::Method { class, self_param },
    (KindTemplate::Constructor(class), Some(self_param)) => HirFunctionKind::Constructor { class, self_param },
    (KindTemplate::Destructor(class), Some(self_param)) => HirFunctionKind::Destructor { class, self_param },
    _ => HirFunctionKind::Free, // défensif
};
```

Le commentaire (`:331-335`) présente le `_ => Free` comme un garde-fou
« le caller a oublié `with_self` ». Mais `self_param_alloc_id` est
`params.first()`, qui — en l'absence de `self` injecté **mais avec des
params utilisateur** — est le **premier param utilisateur**. Le match
tombe alors dans le bras `(Method(class), Some(self_param))` et **lie
`self_param` au premier argument utilisateur** au lieu de tomber dans le
fallback `Free`. Le garde ne capte donc QUE le cas zéro-param. Pour une
méthode/ctor/dtor avec arguments, l'oubli de `with_self` produit
silencieusement un kind mal taggé pointant un mauvais `self_param`
(GEP/`this` corrompu) — au lieu d'échouer franchement.

En pratique « ne peut pas arriver » (tous les `convert_*` appellent
`with_self`/`StaticMethod`), mais c'est exactement le genre de garde qui
masque un bug de programmation au lieu de le signaler.
**FIX :** suivre un flag explicite « self injecté » (pas `params.first()`)
pour décider, et remplacer le `_ => Free` muet par un `internal_err`
propagé (CONV-023 autorise l'erreur interne typée) ou un
`debug_assert!` ciblant le cas « template porteur de self sans self
injecté ».

---

### [S3-004] Duplication `is_owned_heap_field` ⇄ `owned_field_cleanup` (canal de drift documenté mais évitable)
**Fichier :** `synth_dtor.rs:42-84`.

Les deux fonctions énumèrent **le même** ensemble de variantes
`HirType` (`Array{Dynamic}`, `HeapShared`, `HeapOwned`, `HeapWeak`). Le
commentaire `:70-73` reconnaît qu'elles « doivent rester en lockstep ».
Or `is_owned_heap_field(ty)` est exactement
`owned_field_cleanup(ty, &∅).is_some()` : la décision Some/None de
`owned_field_cleanup` ne dépend **pas** de `has_dtor` (ce dernier ne
nourrit que la *charge* interne — `ArrayElementCleanup`, le `TypeId` du
`DropObject`), seulement les variantes matchées. Le canal de drift est
donc supprimable.
**FIX :**
```rust
fn is_owned_heap_field(ty: &HirType) -> bool {
    owned_field_cleanup(ty, &HashSet::new()).is_some()
}
```
Une seule source de vérité pour « quels champs le dtor synthétisé
libère » ; ajouter une variante possédée future ne pourra plus
désynchroniser le calcul de `all_dtors` (`run`, l.160) de la
classification par champ.

---

### [S3-005] Algorithmique : `class_crate_id` rescanne toutes les fonctions par classe à dtor → O(classes × fonctions)
**Fichier :** `synth_dtor.rs:126-133`, appelé en `run` l.174.

`class_crate_id` fait un `program.functions.iter().find(...)` complet
**par classe** ayant produit un plan. Pour `N` classes à dtor et `F`
fonctions, le coût est O(N×F). Un seul balayage préalable construisant
une `HashMap<TypeId, CrateId>` (clé = `f.kind.class()`) ramène le tout à
O(F) + O(N).
**FIX :** précalculer `class_to_crate: HashMap<TypeId, CrateId>` une fois
avant la boucle de plans, puis lire `class_to_crate.get(&tid)
.copied().unwrap_or(CrateId::ROOT)`. Impact faible aujourd'hui (peu de
classes), mais c'est un quadratique gratuit sur le chemin de build.

---

### [S3-006] Type-pointeur du `self` (`HeapOwned<User(class)>`) reconstruit inline en 3 sites
**Fichiers :** `synth_dtor.rs:200`, `synth_dtor.rs:299-301`, `builder.rs:256`.

L'expression `HirType::HeapOwned(Box::new(HirType::User(class)))` est
réécrite à la main à trois endroits ; `synth_dtor.rs:198` admet même
« Mirrors `function::builder` ». C'est la forme ABI du receveur (pointeur,
pas by-value) — un fait structurel qui devrait avoir un point unique.
**FIX :** un helper centralisé (p.ex. `axle_hir::naming` ou un
`HirType::self_ptr(class)` côté `axle_hir`) consommé par `builder.rs`,
`synth_dtor::run` et `field_cleanup_stmt`. Évite qu'un changement de
convention de passage du `self` (rare mais corrompant) ne soit appliqué
à 2 sites sur 3.

---

### [S3-007] `synth_dtor::run` peut synthétiser un dtor pour une classe générique non-instanciée (champs `TypeParam`)
**Fichier :** `synth_dtor.rs:158-165` (boucle sur `program.types`).

`run` itère tous les `program.types` sans filtrer les templates
génériques non instanciés. Une classe template `ArrayList<T>` portant un
champ `T[] backing` matche `is_owned_heap_field(Array{Dynamic})` → un dtor
lui est synthétisé, avec `ArrayElementCleanup::classify` sur un élément
`TypeParam`. `destructors.md:43-53` indique que pour les collections
stdlib génériques l'`element_cleanup` est gelé à `None` (élément
`TypeParam`) et que la marche d'éléments ne tourne jamais — donc
*probablement inoffensif* (dtor jamais invoqué pour le template brut).
**(à confirmer)** : vérifier que ces dtors « template » ne sont jamais
enregistrés/appelés et ne polluent pas le registre de destructeurs lu par
escape/arena. Si bénin, ajouter un commentaire « pourquoi c'est sûr » ;
sinon, sauter les classes à `type_params` non vides.

---

### [S4-008] Tailles de fichiers : NON conformes à l'hypothèse du brief — pas de violation CONV-017
**Fichiers :** `synth_dtor.rs`, `function/mod.rs`.

Le brief évoque « function/mod 546, synth_dtor 538 → split ». **Après
exclusion des modules de test inline** (CONV-017 compte les lignes de
*production* hors `#[cfg(test)]`) :
- `synth_dtor.rs` : tests dès l.359 → **~358 lignes de prod** (< 450).
- `function/mod.rs` : tests dès l.261 → **~260 lignes de prod** (< 450).
- `builder.rs` : 365 l., pas de module test → 365 prod (< 450).
- `synthesis.rs` : 364 l., pas de module test → 364 prod (< 450).

**Aucun de ces fichiers ne viole CONV-017.** Aucun découpage n'est requis
pour la conformité. (Si un découpage est tout de même souhaité pour la
lisibilité, le candidat naturel de `synth_dtor.rs` serait d'extraire
`FieldCleanup`/`OwnedField`/`owned_field_cleanup` dans un sous-module
`synth_dtor/classify.rs` et `build_body`/`field_cleanup_stmt` dans
`synth_dtor/emit.rs` — mais c'est du confort, pas une dette.)

---

## Doublons

1. **`is_owned_heap_field` ⇄ `owned_field_cleanup`** (`synth_dtor.rs:42-84`)
   — même ensemble de variantes énuméré deux fois, « lockstep »
   documenté ; réductible à `owned_field_cleanup(ty, &∅).is_some()`.
   Voir **S3-004**.
2. **Type-pointeur `self` `HeapOwned<User(class)>`** réécrit en 3 sites
   (`synth_dtor.rs:200`, `:299`, `builder.rs:256`). Voir **S3-006**.
3. **Pattern « build builder + `.build(body)` » des `convert_*`**
   (`function/mod.rs` : `convert`, `convert_method`, `convert_constructor`,
   `convert_destructor`, `convert_impl_self_method`) — légère répétition
   de la chaîne `with_return_type/with_throws`, mais c'est précisément le
   rôle assumé du builder et chaque entrée diverge sur la forme du `self`/
   kind. **Pas d'action** : factorisation supplémentaire nuirait à la
   lisibilité (les divergences sont sémantiques, cf. CONV-010/011).

---

## Fichiers trop longs / découpage

**Aucune violation CONV-017** une fois les modules de test exclus (détail
chiffré en **S4-008**). L'hypothèse « 546 / 538 → split » du brief repose
sur le total brut incluant les tests ; en lignes de production tous les
fichiers du périmètre sont ≤ 365. Découpage facultatif (confort) noté en
S4-008, non requis.

---

## Centralisation / SSOT

**Conforme — points positifs :**
- Mangling des dtor/ctor centralisé : `naming::dtor_of` (utilisé en
  `synth_dtor.rs:187` **et** `function/mod.rs:248,253`), `naming::ctor_of`
  (`function/mod.rs:212,217`), `naming::llvm_name` (`:138`),
  `naming::SELF_PARAM_NAME` (`builder.rs:234,258`, et les tests). Aucune
  string de symbole hardcodée. SSOT dtor mangling = `axle_hir::naming` ✅.
- `CrateId::ROOT` comme fallback unique (`synth_dtor.rs:132,266`).
- `HirParameter::self_param(class, span)` sert de base partagée pour le
  param `self` (override `ty`/`id` via `..`), réutilisé en
  `synth_dtor.rs:201` et `builder.rs:273` — bonne centralisation partielle.

**À améliorer :**
- Type-pointeur du `self` non centralisé (3 sites inline) — **S3-006**.
- `ctor_inits_all` : stampé par `hir_analyses/ctor_init.rs` (writer
  unique, conforme « sema decides »), lu par codegen
  `alloc/heap.rs:201` — la chaîne SSOT est saine **hors** périmètre de
  fichiers ; le seul point sensible côté périmètre est l'usage de
  `nullable:false` qui suppose un invariant que `ctor_init` ne garantit
  pas (**S2-002**).

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Sujet | Action |
|---|---|---|---|---|
| S2-001 | S2 | `synth_dtor.rs:234` ; `drop_insertion/mod.rs:171` ; `destructors.md:7` | Dtor explicite n'auto-libère pas les champs heap → fuite muette + doc qui ment | Trancher l'intention ; corriger la doc (CONV-035) et/ou append cleanup + diagnostic |
| S2-002 | S2 (potentiel S1) | `synth_dtor.rs:338-345` | `DropObject{nullable:false}` suppose champ jamais-null ; incohérent avec `Free` null-safe | Prouver l'invariant d'init forcée **ou** `nullable:true` |
| S2-003 | S2 | `builder.rs:318-336` | Garde `_ => Free` fuyante : Method/Ctor/Dtor sans `with_self` + params → `self` = 1er arg user | Flag explicite « self injecté » + `internal_err` au lieu du fallback muet |
| S3-004 | S3 | `synth_dtor.rs:42-84` | Dup `is_owned_heap_field`/`owned_field_cleanup` | `owned_field_cleanup(ty,&∅).is_some()` |
| S3-005 | S3 | `synth_dtor.rs:126-133` | `class_crate_id` O(N×F) | Précalcul `HashMap<TypeId,CrateId>` |
| S3-006 | S3 | `synth_dtor.rs:200,299`, `builder.rs:256` | Type-pointeur `self` inline ×3 | Helper `self_ptr(class)` |
| S3-007 | S3 | `synth_dtor.rs:158-165` | Dtor synthétisé pour template générique non-instancié | Confirmer bénin + commenter, sinon filtrer `type_params` |
| S4-008 | S4 | `synth_dtor.rs`, `function/mod.rs` | Tailles « 538/546 » = tests inclus ; prod ≤ 358 | Aucune action CONV-017 ; découpage facultatif |

**Conclusion.** Le cœur mémoire est solide : ordre de drop inverse de
l'init, pas de chaînage base→dérivé, exactement un dtor libère le layout
aplati (zéro double-free détecté). Les deux risques réels à instruire
sont des **fuites/null-deref latents** : (1) les champs heap d'une classe
à `drop()` explicite ne sont libérés par personne alors que la doc promet
le contraire (S2-001), et (2) `nullable:false` sur `DropObject` suppose une
non-nullité que `ctor_init`/`zero_init` ne garantissent pas (S2-002). Les
deux méritent une vérification ciblée des checks d'initialisation amont
(hors périmètre de fichiers, donc marqués « à confirmer »).
