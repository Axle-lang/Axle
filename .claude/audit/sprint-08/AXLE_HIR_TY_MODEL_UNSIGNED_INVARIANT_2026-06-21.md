# Audit — `axle_hir::ty` : modèle `HirType`, primitives entières signées, invariant `is_integer`

**Thématique** : modèle de type HIR (`crates/axle_hir/src/ty/{mod,classify,peel,tier}.rs`) — enum `HirType`, primitives entières uniquement signées (`I8..I64`, invariant load-bearing du `const_fold`), prédicats (`is_integer`, `is_float`, …), peelers de wrappers, classification de tier mémoire.
**Sévérité dominante** : **S3** (dette de convention / fragilité d'invariant). Un point **S2** latent (cohérence du gate `free()` vis-à-vis `HeapWeak`) est rattaché à l'aval mais documenté ici parce qu'il découle d'un choix de modèle dans `classify.rs`.
**Risque de régression** : **très faible**. Toutes les corrections proposées sont iso-sémantiques (remplacer un `matches!` par un `match` exhaustif énumérant les mêmes variants ⇒ même valeur de vérité runtime ; ajout de tests ; clarifications de doc). Aucune ne change le comportement observable, ni les samples, ni les invariants sema.

---

## Constat global de santé (calibrage)

Le périmètre est, dans l'ensemble, **sain et soigné**. Points objectivement bons à préserver tels quels :

- **Aucun `unsafe`, aucun pointeur brut, aucune arithmétique d'adresse** dans tout `ty/` : c'est de la donnée pure (L1). Rien à sécuriser côté mémoire *dans ce périmètre*. La sûreté mémoire se joue chez les consommateurs (codegen/sema).
- **Aucun `unwrap`/`expect`/`panic` en prod** : les seuls `panic!`/`Span::dummy()` sont dans des `#[cfg(test)]` (`mod.rs:293`, `tier.rs:114`, etc.), conformes à CONV-021/033.
- **Invariant "entiers signés uniquement" cohérent et délibéré**. `is_integer` exclut `Char` (codepoint 32 bits) et `Bool` ; cette exclusion est *load-bearing* et respectée en aval :
  - `const_fold.rs:102,116` gate le folding sur `expr.ty.is_integer()` ⇒ un `Char`/`Bool` n'est jamais replié comme `IntLiteral` (correct : la table `signed_range_of` ne couvre que `I8..I64`).
  - `assignability/rules.rs:259` : la règle de widening `from.is_integer() && to.is_integer()` exclut `Char`, donc `Char` n'est pas assignable comme un entier (intentionnel).
  - `int_bit_width` (classify.rs:347) renvoie `None` pour `Char`/`Bool`, séparant proprement « largeur de stockage » (`storage_bit_width`) de « largeur entière véritable » (shift/widening).
  La cohérence de cette tripartition (`storage_size_bytes` / `storage_bit_width` / `int_bit_width`) est exemplaire.
- **La majorité des méthodes `match self { … }` sont exhaustives sans bras `_`** (`array_element`, `peel_*`, `mono_dimension`, `storage_size_bytes`, `int_bit_width`, `type_tier`, `peel_class_id`, `with_class_id`), donc protégées au compile-time par `wildcard_enum_match_arm = "deny"` (workspace `Cargo.toml:189`). C'est exactement la discipline voulue par CONV-003/028.
- **`HeapWeak` est correctement modélisé** comme aliasant le même bloc que `HeapShared` mais distinct pour son drop (`axle_weak_decrement`) — et il est bien **exclu de `type_tier`** (tier.rs:84, un weak ne *possède* pas, ne *pin* aucun tier). Doc claire.
- Les peelers `peel_indexable` (sur double wrapper `Heap<Heap<T>>` → renvoie `Heap<T>` comme élément) sont **corrects** : un buffer de pointeurs s'indexe en un pointeur. Pas de bug ici malgré l'apparence.

Ce qui suit sont des durcissements ciblés, pas des corrections de bugs ouverts.

---

## Finding 1 — Les prédicats `is_*` à base de `matches!` échappent au filet d'exhaustivité (fragilité de la liste-blanche)

### Le fait

Dans `crates/axle_hir/src/ty/classify.rs`, huit prédicats sont écrits en `matches!(self, …)` (liste-blanche), pas en `match self { … }` exhaustif :

```rust
// classify.rs:7
pub fn is_integer(&self) -> bool {
    matches!(self, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
}
// + is_float (15), is_numeric (20, dérivé), is_bool (25), is_string (30),
//   is_nonnull_pointer (118), is_by_value_scalar (133),
//   is_pointer_like (210), is_dynamic_array (241), fits_in_ssa_value (280)
```

Le reste du fichier (`array_element`, `mono_dimension`, `storage_size_bytes`, `int_bit_width`, …) énumère **tous** les variants, précisément parce que le crate déclare `wildcard_enum_match_arm = "deny"`. Or **`matches!` n'est pas concerné par ce lint** : il n'a pas de bras `_` visible et accepte une nouvelle variante en la classant silencieusement comme « non-matchée » (⇒ `false`).

### Pourquoi c'est un risque

Le contrat fondateur ("sema décide, codegen lit") repose sur le fait que l'ajout d'une variante `HirType` **casse la compilation** à chaque site de décision, forçant une revue explicite. Les `match` exhaustifs honorent ce contrat ; les `matches!` le contournent. Concrètement, le jour où l'on ajoute (par ex.) un futur `HirType::U32` ou un `HirType::Float128` :

- `is_integer()` renverrait **silencieusement `false`** pour `U32` ⇒ `const_fold` ne le replierait pas (acceptable), mais surtout `assignability/rules.rs:259` ne le traiterait **pas comme un entier** ⇒ widening incohérent, *sans aucune erreur de compilation pour avertir le mainteneur*.
- `is_pointer_like()` renverrait `false` pour une éventuelle nouvelle variante pointeur ⇒ `free()` (via `is_freeable`), le `nonnull` metadata, l'indexation : tous rateraient le nouveau pointeur **en silence**. C'est exactement le canal de drift le plus coûteux (corruption sans diagnostic) que CONV-001/003 cherchent à fermer.

C'est la « liste-blanche fragile » visée par la mission.

### Correction / durcissement proposé (iso-sémantique)

Réécrire chaque prédicat en `match self { … => true, <tous les autres> => false }` énumérés, sur le modèle déjà appliqué dans le même fichier par `array_element`/`mono_dimension`. La valeur de vérité runtime est **identique** ; le seul effet est que l'ajout d'une variante devient une erreur de compilation à corriger explicitement. Exemple pour `is_integer` :

```rust
pub fn is_integer(&self) -> bool {
    match self {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 => true,
        HirType::F32 | HirType::F64 | HirType::Bool | HirType::Char
        | HirType::Unit | HirType::String | HirType::ArenaRef(..)
        | HirType::HeapOwned(_) | HirType::HeapShared(_) | HirType::HeapWeak(_)
        | HirType::Borrow(_) | HirType::Ptr(_) | HirType::Array { .. }
        | HirType::Tuple(_) | HirType::Function(_) | HirType::Task(_)
        | HirType::Future(_) | HirType::Nullable(_) | HirType::Range(_)
        | HirType::Vec { .. } | HirType::User(_) | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}
```

`is_numeric` (dérivé de `is_integer || is_float`) reste tel quel — il hérite automatiquement du filet une fois ses deux briques converties. Priorité de conversion par criticité du consommateur : `is_integer`, `is_pointer_like`, `is_nonnull_pointer`, `fits_in_ssa_value`, `is_by_value_scalar` d'abord (décisions mémoire/ABI), puis `is_float`/`is_bool`/`is_string`/`is_dynamic_array`.

### Sévérité
**S3** (dette de convention + fragilité d'invariant ; pas de bug actif, mais affaiblit la garantie compile-time que tout le reste du module respecte).

---

## Finding 2 — `is_integer` n'a aucun test de non-appartenance ciblant les frontières dangereuses (`Char`, pointeurs)

### Le fait

Le seul test touchant `is_integer` est `mod.rs:174` :

```rust
assert!(HirType::I32.is_integer());
assert!(!HirType::Bool.is_numeric());
```

Il n'existe **aucune assertion** vérifiant que `HirType::Char.is_integer() == false`, ni que les wrappers pointeur / `Vec` ne sont pas entiers. Or `Char` est précisément le piège : c'est un entier 32 bits *physiquement* (`storage_size_bytes == 4`, `mono_dimension == "i32"`) mais **pas** un entier *au sens arithmétique/widening* (`is_integer == false`, `int_bit_width == None`). Cet écart est l'invariant load-bearing de tout le périmètre, et il n'est pas verrouillé par un test.

### Pourquoi c'est un risque

Si un futur refactor « simplifiait » `is_integer` pour y inclure `Char` (tentation naturelle vu que `mono_dimension(Char) == "i32"`), rien ne romprait dans la suite de tests de `ty/` : la régression ne se révélerait que loin en aval (const_fold repliant un `Char` hors-range, ou widening `Char→I64` accepté à tort dans `assignability`). CONV-033 exige happy path **et** cas négatif par unité ; ici le cas négatif critique manque.

### Correction / durcissement proposé (iso-sémantique)

Ajouter dans `mod.rs::tests` (ou `classify.rs::tests`) un test verrouillant explicitement la frontière — il documente l'invariant autant qu'il le protège :

```rust
#[test]
fn char_is_storage_int_but_not_arithmetic_int() {
    // Char est 4 octets et mono-dimension "i32" cote stockage/ABI…
    assert_eq!(HirType::Char.storage_size_bytes(), Some(4));
    assert_eq!(HirType::Char.mono_dimension(), Some("i32"));
    // …mais N'EST PAS un entier au sens arithmetique : invariant
    // load-bearing du const_fold et du widening d'assignability.
    assert!(!HirType::Char.is_integer());
    assert!(!HirType::Char.is_numeric());
    assert_eq!(HirType::Char.int_bit_width(), None);
}

#[test]
fn pointer_and_vector_are_not_integers() {
    assert!(!HirType::HeapOwned(Box::new(HirType::I32)).is_integer());
    assert!(!HirType::Ptr(Some(Box::new(HirType::I8))).is_integer());
    assert!(!HirType::Vec { elem: Box::new(HirType::I32), lanes: 4, signed: true }.is_integer());
}
```

### Sévérité
**S3** (lacune de test sur l'invariant central du périmètre).

---

## Finding 3 — `is_freeable` (donc le gate `free()`) accepte `HeapWeak` : `free(weak)` traverse sema

### Le fait

`classify.rs:232` :

```rust
pub fn is_freeable(&self) -> bool {
    self.is_pointer_like() || matches!(self, HirType::Array { .. } | HirType::Ptr(_))
}
```

et `is_pointer_like` (classify.rs:210) **inclut `HeapWeak(_)`**. `is_freeable` a un unique consommateur en prod : la validation du statement `free(...)` dans `crates/axle_sema/src/hir_builder/stmt/misc.rs:45` :

```rust
if !matches!(v.ty, HirType::Error) && !v.ty.is_freeable() {
    ctx.err(SemanticError::free_not_pointer(&found, span));
}
```

Conséquence : un `free(w)` où `w : Weak<T>` (produit par `Shared.downgrade()`) **passe** la validation sema, alors qu'un weak n'est pas propriétaire et ne doit jamais libérer le bloc (le bloc shared est libéré par `axle_shared_free` quand le compteur fort atteint zéro). Le doc de `is_freeable` (classify.rs:221-234) énumère « le set `is_pointer_like` plus `Array` et `Ptr` » sans mentionner que `HeapWeak` y est embarqué — l'inclusion est implicite et non intentionnelle au regard de la sémantique weak.

### Pourquoi c'est un risque

C'est un **état illégal rendu représentable** au niveau du gate : libérer manuellement via une vue faible est précisément ce que la distinction `HeapWeak`/`HeapShared` existe pour interdire. Selon ce que le lowering codegen de `Free` fait d'un `HeapWeak` (il n'y a pas de branche `HeapWeak` dédiée dans `alloc/free.rs`), le risque va du double-free (si le pointeur weak est traité comme owned) à un decrement de compteur incohérent. Même si aujourd'hui aucun sample n'exerce `free(weak)`, le modèle ne *prouve* pas l'absence du cas — il l'autorise.

### Correction / durcissement proposé (iso-sémantique)

Iso-sémantique vis-à-vis des programmes valides existants (aucun ne fait `free(weak)`), donc aucun sample ne change. Deux options, par ordre de préférence :

1. **Découpler `is_freeable` de `is_pointer_like`** en énumérant explicitement le set freeable sans `HeapWeak`, et documenter l'exclusion :
   ```rust
   /// `HeapWeak` est exclu : une vue faible n'est pas proprietaire et
   /// ne libere jamais le bloc (release weak via `axle_weak_decrement`).
   pub fn is_freeable(&self) -> bool {
       matches!(
           self,
           HirType::HeapOwned(_) | HirType::HeapShared(_)
               | HirType::Borrow(_) | HirType::ArenaRef(..)
               | HirType::Array { .. } | HirType::Ptr(_)
       )
   }
   ```
   (Conserver `is_pointer_like` tel quel — il est utilisé par l'indexation/le nonnull où `HeapWeak` est légitimement un pointeur non-nul.)

2. Si l'on veut garder `is_freeable` adossé à `is_pointer_like`, retirer la branche `is_freeable` du gate `free()` et y substituer un prédicat dédié `is_user_freeable()` portant l'exclusion de `HeapWeak`.

Avant de l'appliquer, vérifier qu'il existe (ou ajouter) un sample `compile_fail` `free_weak_rejected.axle` pour matérialiser le contrat — sans quoi la correction n'est pas couverte (CONV-034).

### Sévérité
**S2** (cohérence de modèle / sûreté mémoire latente : autorise un statement de libération sémantiquement interdit sur une vue faible ; pas de crash prouvé aujourd'hui faute de sample exerçant le cas, d'où S2 et non S1).

---

## Finding 4 — Adjacence : `signed_range_of` (table soeur de l'invariant) garde un bras `_` qui rouvre le canal de drift

### Le fait

Hors périmètre strict mais **co-dépendant de l'invariant entier signé** : `crates/axle_sema/src/hir_builder/int_eval/limits.rs:12` :

```rust
pub(crate) fn signed_range_of(ty: &HirType) -> Option<(i64, i64)> {
    Some(match ty {
        HirType::I8 => (i8::MIN as i64, i8::MAX as i64),
        // … I16, I32, I64 …
        _ => return None,
    })
}
```

Cette table est la *contrepartie* de `is_integer` : `const_fold` n'évalue un nœud que si `is_integer()` est vrai, puis vérifie `fits(value, ty)` qui s'appuie sur `signed_range_of`. Le bras `_ => return None` (et `fits` qui renvoie alors `true`, « no constraint ») signifie qu'un futur variant entier non listé ici **passerait tous les contrôles de range** : `const_fold` replierait des valeurs hors-range sans broncher.

### Pourquoi c'est un risque

Les deux moitiés de l'invariant (`is_integer` côté `axle_hir`, `signed_range_of` côté `axle_sema`) doivent rester verrouillées **ensemble**. Si seul `is_integer` est durci (Finding 1) mais que `signed_range_of` garde son `_`, l'ajout d'un entier ferait échouer le compile à un endroit (le `match` de `is_integer`) mais pas à l'autre — incohérence partielle. Le `_` ici est un faux-ami : il a l'air anodin mais c'est un point de fold non gardé.

### Correction / durcissement proposé (iso-sémantique)

Énumérer les variants non-entiers explicitement (même valeur runtime ; `signed_range_of` continue de renvoyer `None` pour eux) afin que `signed_range_of` casse aussi à la compilation au prochain entier ajouté. Iso-sémantique pour tout type existant. À traiter dans le même lot que le Finding 1 pour que l'invariant reste atomique.

### Sévérité
**S3** (dette de convention sur la table soeur ; adjacent au périmètre, signalé pour cohérence).

---

## Finding 5 — Doc de `HirType::Ptr` : la garantie `unsafe` est dans le commentaire mais pas reliée au gate qui l'applique

### Le fait

`mod.rs:99-106` documente `Ptr` : « reading or writing through it requires an `unsafe { }` block ». C'est une affirmation de contrat, mais le commentaire ne pointe pas vers le mécanisme qui l'**applique** (le watchdog `check_no_raw_ptr_outside_unsafe.sh` et la garde sema E0707 mentionnés dans CONVENTIONS §11). Un lecteur du modèle ne sait pas si la phrase est un vœu ou une garantie tenue ailleurs.

### Pourquoi c'est un risque

Faible — purement documentaire. Mais CONV-036 demande que la doc d'aire « renvoie la vérité » et que les références pointent vers des cibles réelles. Une garantie de sûreté énoncée sans son point d'application invite un futur mainteneur à croire que le type seul la garantit.

### Correction / durcissement proposé (iso-sémantique)

Compléter la phrase de doc (timeless, sans marqueur temporel) pour relier la contrainte à son garde : « … requires an `unsafe { }` block — enforced sema-side (the raw-deref check), not by this type alone. » Aucun changement de code.

### Sévérité
**S4** (info / doc).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression | Action |
|---|---------|---------------|----------|------------|--------|
| 3 | `is_freeable` accepte `HeapWeak` ⇒ `free(weak)` passe sema (état illégal représentable, double-free/decrement latent) | `classify.rs:232` (+ consommateur `axle_sema/.../stmt/misc.rs:45`) | **S2** | Très faible (aucun sample valide n'exerce le cas) | Découpler `is_freeable` du set pointeur, exclure `HeapWeak`, ajouter `compile_fail` |
| 1 | Prédicats `is_*` en `matches!` échappent au filet `wildcard_enum_match_arm` (liste-blanche fragile) | `classify.rs:7,15,25,30,118,133,210,241,280` | **S3** | Nulle (iso-vérité) | Réécrire en `match` exhaustif énuméré |
| 4 | `signed_range_of` garde un bras `_` — moitié soeur de l'invariant entier non gardée | `axle_sema/.../int_eval/limits.rs:12` | **S3** | Nulle | Énumérer les non-entiers ; lot commun avec #1 |
| 2 | Aucun test négatif verrouillant `Char`/pointeurs hors de `is_integer` (invariant central) | `mod.rs:174` (tests) | **S3** | Nulle (ajout de tests) | Ajouter tests de frontière `Char`/`Ptr`/`Vec` |
| 5 | Doc `Ptr` énonce la garantie `unsafe` sans relier son point d'application | `mod.rs:99-106` | **S4** | Nulle | Compléter la phrase de doc |

**Aucun bug actif de sûreté mémoire dans le périmètre `ty/`** (donnée pure, zéro `unsafe`/ptr/cast). Le seul point à effet mémoire potentiel (#3) vit au gate `free()` en aval et découle d'un choix de modèle dans `classify.rs`. Le cœur de l'invariant « entiers signés uniquement » est **correct et cohérent** de bout en bout ; les corrections proposées le **verrouillent** (compile-time + tests) sans rien changer au comportement observable.
