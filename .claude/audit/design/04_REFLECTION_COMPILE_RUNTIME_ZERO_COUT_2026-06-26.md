# 04 — Réflexion compile-time & runtime à coût nul (+ ORM)

> **Date** : 26 juin 2026 · **Sprint** : sprint-10
> **Objet** : comment offrir « les mêmes possibilités que Java/TypeScript » — itérer les champs et méthodes, lire quelles annotations portent quels champs, lire/écrire des champs, construire des objets ORM — **sans aucun coût à l'exécution ni alourdissement du binaire**. Pilier introduit au rapport 02, détaillé ici.
> **Cadre consigne** : pas de feature de langage livrée ce sprint. Ce rapport **conçoit** la réflexion de sorte qu'elle soit une *addition feuille* (un handler + un builtin) une fois le moteur en place. Il prouve la propriété « zéro coût » par construction.

---

## Table des matières

1. Deux régimes de réflexion : statique (par défaut) vs dynamique (opt-in)
2. Le socle déjà présent : ordre des champs + slot `__type_id`
3. Réflexion compile-time : modèle, API, lowering
4. Réflexion runtime opt-in : table statique clé `__type_id`
5. ORM sans `@derive` : construire/lire des objets génériquement
6. Garanties « zéro coût / zéro bloat » + watchdogs
7. Frontière feature : ce qui est conçu vs ce qui est livré

---

## 1. Deux régimes de réflexion

```
  RÉGIME STATIQUE (défaut, 100 % des cas ORM/sérialisation typés)
  ────────────────────────────────────────────────────────────────
  Le type est connu au site d'appel  → tout est résolu par sema.
  SURFACE = module `std::reflect` importé, appel nu (comme parseI32) :
    use std::reflect::getFields;
    for (f of getFields<User>()) { write(row, f.name, f.get(user)) }
                       │
                       ▼ sema déroule la boucle sur la liste de champs connue
  emit: GEP user, 1 → name ; GEP user, 2 → email ; …   (GEP/load/store directs)
  COÛT RUNTIME : 0. COÛT BINAIRE : exactement le code écrit à la main.

  RÉGIME DYNAMIQUE (opt-in, seulement si un récepteur POLYMORPHE est réfléchi)
  ────────────────────────────────────────────────────────────────
  Le type concret n'est connu qu'au runtime (récepteur derrière un trait).
  SURFACE = même module ; le type statique est un trait-object (dispatch RTTI) :
    fn dump(x : dyn Entity) { for (f of fieldsOf(x)) { … } }
                       │
                       ▼ sema émet une TABLE STATIQUE const, indexée par __type_id
  runtime: tid = load x.__type_id ; row = REFLECT_TABLE[tid] ; itère row.fields
  COÛT RUNTIME : un load + une indexation (uniquement sur ces sites).
  COÛT BINAIRE : une table const par type RÉELLEMENT réfléchi dynamiquement.
```

> Le point clé : **le régime statique couvre tout l'ORM typé** (le cas dominant). La table runtime
> n'est émise que si du code réfléchit un type derrière une indirection — et alors seulement pour
> les types concernés. C'est l'exact « pay-for-what-you-use » demandé.

---

## 2. Le socle déjà présent (rien à inventer côté layout)

L'audit (rapport 01) a confirmé deux faits **déjà vrais dans le codebase**, qui rendent la réflexion
statique gratuite :

1. **Placement des champs décidé à la compilation.**
   Sema assigne à chaque champ son slot (`hir_analyses::field_layout` → `HirProgram::field_slots`)
   et `decl_types.rs::permute` place les types LLVM dans ces slots ; l'index utilisateur est
   traduit à chaque accès par `ProgramCodegen::phys_field_index`. Le compilateur connaît donc, pour
   chaque type, la suite exacte `(name, ty, slot)`. **Aucune table de layout n'est nécessaire** pour
   itérer les champs : c'est une donnée de compilation.

2. **Slot RTTI `__type_id : i32` déjà émis là où il compte.**
   `decl_types.rs::body_field_types` : une classe **polymorphe** porte le slot `__type_id : i32` en
   tête (index 0), « readable through any base/trait-typed receiver ». Une classe prouvée monomorphe
   ne le porte pas — `ClassFacts::rtti` vaut alors `RttiLayout::Tagless`, stampé par
   `hir_analyses::rtti_layout` — mais c'est précisément la classe qu'aucun récepteur polymorphe ne
   peut atteindre, donc jamais une ligne de la table runtime. Le régime dynamique s'indexe ainsi sur
   un tag qui existe déjà pour le dispatch : on ne paie pas un octet de plus pour la clé.

`phys_field_index` (codegen) compose déjà le décalage du header et la permutation de slots. La
réflexion réutilise ce helper tel quel.

---

## 3. Réflexion compile-time : modèle, API, lowering

### 3.1 Le modèle (sema, `axle_sema::attr::reflect`)

```rust
// reflect/fields.rs — purement compile-time, aucune trace runtime
pub struct ReflectField<'h> {
    pub name: &'h str,
    pub ty: &'h HirType,
    pub index: u32,          // index physique (post-__type_id), prêt pour le GEP
    pub attrs: &'h AttrSet,  // ← les annotations du champ (manque C comblé)
}

/// Renvoie les champs d'un type DANS L'ORDRE DE DÉCLARATION (= ordre LLVM).
pub fn fields_of<'h>(prog: &'h HirProgram, ty: TypeId) -> Vec<ReflectField<'h>>;

/// Méthodes de la classe (FunctionId + nom + signature + attrs).
pub fn methods_of<'h>(prog: &'h HirProgram, ty: TypeId) -> Vec<ReflectMethod<'h>>;

/// Les attributs d'un item quelconque (fn / champ / classe / param).
pub fn attrs_of<'h>(prog: &'h HirProgram, item: ReflectItem) -> &'h AttrSet;
```

> Ces fonctions ne sont **que des vues** sur le HIR déjà construit. Elles n'allouent rien de durable,
> n'émettent rien : elles servent au *lowering* des builtins de réflexion et au LSP.

### 3.2 L'API surface (conçue ; livrée en feature ultérieure)

> Forme idiomatique Axle : la réflexion **n'est pas** greffée sur chaque classe (les classes
> utilisateur restent nues). C'est un **module stdlib `std::reflect`** que l'on *importe à la
> demande* — exactement le moule `use` + appel nu de `std::text` (`parseI32`, `jsonValidate`…),
> en `camelCase`. Le type cible entre par l'une des deux seules portes admises par le modèle :
> un **paramètre générique** `<T>` (monomorphisé, comme `Box<T>`) ou le **type statique d'une
> instance** passée en argument. Aucun type n'est jamais une valeur runtime.

```axle
use std::reflect::{getFields, fieldsOf, getField};

// (a) générique — type fourni explicitement, sans instance (cas ORM « construire un T »)
for (f of getFields<User>()) {
    print(f.name);                            // "id", "email", …
    if (f.has(@Column)) {                     // quel champ porte quelle annotation
        let col : string = f.attr(@Column).arg(0); // lire l'argument de l'annotation
    }
}

// (b) instance — type inféré du type statique de l'argument (sucre, zéro générique à écrire)
for (f of fieldsOf(user)) { write(row, f.name, f.get(user)); }

// (c) champ nommé + lecture/écriture — GEP direct ; get/set opèrent sur l'instance
let v : string = getField<User>("email").get(user);   // → load (GEP user, idx_email)
getField<User>("email").set(user, "x@y.z");           // → store (GEP user, idx_email)
```

> Le descripteur `f` porte des **méthodes d'instance** (`f.name`, `f.has`, `f.attr`, `f.attrOr`,
> `f.get(obj)`, `f.set(obj, v)`) — cohérent avec `obj.method()`. Comme tout est résolu pour un `T`
> concret, ces appels se déplient en accès directs (cf. 3.3).

### 3.3 Le lowering (sema → HIR → codegen), entièrement déroulé

```
  getFields<User>()             ──sema──►  liste statique [F0(id,i64,1), F1(email,Str,2), …]
  for (f of <liste statique>)   ──sema──►  DÉROULEMENT : un corps cloné par champ
  f.get(user)  (dans le corps)  ──sema──►  HirExprKind::Field { index: F_i.index }
                                ──codegen► GEP %user, i32 idx ; load
  f.name                        ──sema──►  HirExprKind::Global(StringId du nom)  (constante inline)
  f.has(@Column)                ──sema──►  bool constant (true/false) → DCE élimine la branche morte
```

Résultat : le code généré est **identique** à une sérialisation écrite à la main, champ par champ.
La boucle `for (f of getFields<User>())` n'existe plus dans le binaire — elle est dépliée à la
compilation. C'est la même mécanique que les passes existantes `inline_trivial` + `const_fold` +
`dce` (déjà dans `hir_passes/`), réutilisées, pas réinventées.

---

## 4. Réflexion runtime opt-in : table statique clé `__type_id`

### 4.1 Quand (et seulement quand) une table est émise

Une table runtime n'est émise **que** si sema détecte un site `fieldsOf(x)` où `x` est d'un type
*non résolu statiquement* (récepteur polymorphe `dyn Entity`). Le résolveur marque
alors les types concrets atteignables (via la `subclass_closure` **déjà calculée** par
`hir_analyses/subclass_closure.rs`) comme `reflect_runtime_required`.

```
  Détection (sema)                       Émission (codegen, attr_emit/reflect_table.rs)
  ──────────────────                     ──────────────────────────────────────────────
  fieldsOf(x)  où  x : dyn Entity        const REFLECT_TABLE : [TypeMeta; N] = [
   └─ x type dynamique ?                    /* tid=User  */ TypeMeta { fields: &USER_FIELDS, … },
       └─ oui → closure des sous-types       /* tid=Order */ TypeMeta { fields: &ORDER_FIELDS, … },
           └─ marque {User, Order, …}      ];
              reflect_runtime_required     // USER_FIELDS = &[FieldMeta{name:"id", off:8, attr:…}, …]
```

### 4.2 Forme de la table

```
  TypeMeta  { type_id: i32, name: &str, fields: &[FieldMeta], methods: &[MethodMeta] }
  FieldMeta { name: &str, type_tag: i32, offset: i32, attrs: &[AttrMeta] }
  AttrMeta  { name: &str, args: &[AttrArgMeta] }
```

- **Tout `const`, tout en `.rodata`** : aucune allocation, aucune relocation dynamique au-delà des
  pointeurs statiques. Pas de `GC`, pas de pointeur géré, pas de cleanup — conforme à « aucune merde
  mémoire ».
- **Indexée par le `__type_id` déjà chargé** pour le dispatch : `REFLECT_TABLE[load(x.__type_id)]`.
- **Seuls les types réellement réfléchis dynamiquement** ont une ligne. Les autres : zéro octet.

### 4.3 Pourquoi c'est sûr côté mémoire

- La table et ses sous-tables sont des `const` immuables en `.rodata` — durée de vie = programme.
- Aucun champ n'est *déplacé* : `offset` est l'offset LLVM déjà figé par `decl_types`. La réflexion
  *lit* la donnée existante de l'objet ; elle ne crée pas de copie ni de vue propriétaire.
- `set_field` dynamique (si activé) écrit à `(ptr + offset)` avec un check de type-tag : un store
  typé, pas d'`unsafe` exposé à l'utilisateur. `axle_attr` reste `#![forbid(unsafe_code)]` ; le store
  brut vit côté runtime, déjà sous le régime `unsafe` documenté existant.

---

## 5. ORM sans `@derive` : construire / lire des objets génériquement

Objectif consigne : « permettre de construire des objets ORM etc. (à part si on utilise les
@derive) ». La réflexion **statique** répond entièrement, sans macro de dérivation :

```axle
// désérialisation générique d'une ligne SQL en n'importe quel type — zéro @derive
// import à la demande ; le bound `<T: Entity>` réutilise la conformité de trait existante (E0601)
use std::reflect::getFields;

fn from_row<T: Entity>(row : Row) : T {
    let obj : T = T::uninitialized();         // alloc de la taille connue de T (monomorphisée)
    for (f of getFields<T>()) {               // déroulé compile-time (T → type concret)
        let col : string = f.attrOr(@Column, f.name);   // @Column("x") ou défaut = nom du champ
        f.set(obj, row.get(col));             // GEP + store direct, typé par f.ty
    }
    return obj;
}
```

- `getFields<T>()` est **dépliée par sema** : `from_row<User>` devient une suite de
  `row.get("id"); store; row.get("email"); store; …`. Monomorphisé, inliné, **identique au code
  manuel**.
- `@Column("user_id")` est *lu* depuis l'`AttrSet` du champ — l'information que le mécanisme (C)
  rendait impossible (rapport 01 §3) est désormais portée par `HirField.attrs`.
- Symétriquement, `to_row(obj)` itère `for (f of fieldsOf(obj))` et appelle `f.get(obj)`.

> C'est exactement la réflexion ORM de Java (`Field.set/get` + annotations `@Column`), **mais
> entièrement résolue à la compilation** quand le type est connu — le cas ORM normal. Pas de
> `Class.forName`, pas de coût de réflexion.

---

## 6. Garanties « zéro coût / zéro bloat » + watchdogs

| Propriété | Mécanisme | Garde-fou |
|---|---|---|
| Réflexion statique = 0 coût runtime | déroulage sema + GEP directs + DCE | invariant : aucun appel `getFields`/`fieldsOf`/`f.get`/`f.set` ne survit au lowering en mode `-O0` |
| Aucune table émise sans usage dynamique | détection `reflect_runtime_required` | `tools/watchdogs/check_no_reflect_table_without_use.sh` : grep table émise ⇒ doit exister ≥1 site `fieldsOf` sur récepteur `dyn` |
| Clé runtime gratuite | réutilise le `__type_id` que porte déjà toute classe polymorphe | aucun nouveau champ caché ; `decl_types` inchangé |
| Pas de table de layout par défaut | offsets connus à la compilation | la table n'apparaît **que** dans le régime dynamique |
| Aucune merde mémoire | tables `const` en `.rodata`, `axle_attr` forbid(unsafe) | `check_no_raw_ptr_outside_unsafe.sh` (existant) couvre le store dynamique |
| Pas d'alourdissement du binaire pour le code non réflexif | `AttrSet` vide = `Vec` vide = 0 alloc ; handlers `stamp` ne tournent que sur items annotés | mesure : taille binaire des samples `compile_pass` inchangée (±0) |

---

## 7. Frontière feature : dans le mandat vs hors mandat

| Élément | Périmètre du mandat | Justification |
|---|---|---|
| `axle_attr` (AttrSet sur fn/champ/classe) | **dans le mandat** | consolidation : porte l'info aujourd'hui jetée |
| Re-routage `@link_name`/`@vectorize`/`@unroll`/`@derive` via le moteur | **dans le mandat (iso-sémantique)** | aucune nouvelle surface, même comportement |
| `reflect/{fields,methods,query}` (vues sema) | **dans le mandat** | requêtes read-only, servent au LSP + préparent la suite |
| Module surface `std::reflect` (`getFields<T>()`, `fieldsOf(obj)`, `getField<T>(name)`) + `dyn` | **CONÇU, non activé** | feature de langage → respecte « pas de feature cette fois » |
| Porte générique `getFields<T>()` : dépend de la monomorphisation des **fns libres génériques** | **À VALIDER** | parsable (`generic_params` existe) mais non exercée ; repli sûr = facade-classe `Reflect<T>::fields()` (réutilise la monomo de classe, éprouvée comme `Box<T>`). La porte `fieldsOf(obj)` (instance) ne dépend, elle, d'aucun générique |
| Table runtime opt-in + `@Entity`/`@Column` | **CONÇU, non activé** | idem ; devient un handler + un builtin une fois le socle posé |

> Autrement dit : le mandat pose **tout le socle** (donnée, registre, handlers, vues réflexives) de
> façon que la réflexion utilisateur soit, ensuite, *l'ajout d'un fichier handler et d'un builtin*,
> sans retoucher l'architecture. La consigne « débloquer toutes les possibilités de Java/TS » est
> satisfaite *architecturalement* ; son activation surface est une étape feature séparée et
> explicitement bornée.

---

*Fin du document 04. Suite : `03_PLAN_ALGORITHMIQUE_ARBRE_APPEL_2026-06-26.md`.*
