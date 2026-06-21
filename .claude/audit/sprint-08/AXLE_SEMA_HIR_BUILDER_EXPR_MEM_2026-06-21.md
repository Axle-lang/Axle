# Audit sprint-08 — `axle_sema::hir_builder::expr::mem`

**Thématique.** Lowering AST→HIR des expressions à forme-mémoire : allocations nommées
(`new` / `new shared` / arène), `malloc<T>(count)`, littéraux composés
(`[..]`, `(..)`, `T[N](v)`), et accès indexé. Routage tier mémoire **amont**
(le tier définitif est stampé plus tard par `hir_analyses::alloc_routing`).

**Périmètre exact lu intégralement.**
- `crates/axle_sema/src/hir_builder/expr/mem/mod.rs`
- `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs` (399 l.)
- `crates/axle_sema/src/hir_builder/expr/mem/collections.rs` (442 l. dont tests)
- `crates/axle_sema/src/hir_builder/expr/mem/allocation_tests.rs`

**Lectures croisées** (pour comprendre qui consomme les champs stampés ici) :
`hir_analyses/alloc_routing/{mod,strategy}.rs`, `codegen/.../mem/malloc_array.rs`,
`axle_common::limits`, `axle_hir::ty::{peel,classify}`, `hir_builder::ctx::lower_ctx.rs`,
`stdlib_class::instantiate::mod.rs`.

**Sévérité dominante : S3.** Le code est sain sur l'axe n°1 (sûreté mémoire) :
le débordement `count * sizeof` historiquement signalé est désormais **gardé en
aval** (codegen `emit_checked_total_bytes` via `@llvm.umul/uadd.with.overflow.i64`,
+ `MallocRuntimeCheck::RequireNonZero`), et la promotion stack utilise un
`saturating_mul` + double seuil correct. Pas d'`unwrap`/`panic`/`unsafe` en prod
dans le périmètre. Les findings sont des lacunes de diagnostic, de la dette de
doc, et des opportunités de durcissement iso-sémantique.

**Risque de régression des corrections proposées : très faible** (aucune ne
change le HIR produit ni les samples ; ce sont des ajouts de diagnostic dans des
chemins aujourd'hui silencieux, ou de la doc/test).

---

## Ce qui est SAIN (calibrage anti-« correction » destructrice)

Pour éviter qu'un futur passage ne « durcisse » du code déjà correct :

1. **Le `count * sizeof` n'est PAS un bug ici.** `array_repeat_with_target`
   (`collections.rs:117`) fait `elem_bytes.saturating_mul(c)` puis compare aux
   seuils : un overflow sature à `u64::MAX > STACK_ARRAY_BYTES_THRESHOLD` → chute
   sur le chemin tas. Aucun UB. Le commentaire l'explique correctement.
   Côté `malloc<T>`, le builder **ne calcule aucune taille** ; le produit réel est
   émis par codegen `array_total_bytes`/`emit_checked_total_bytes` avec
   `checked_mul`/`checked_add` (const) et intrinsics overflow (dynamique). Le
   double-free / under-alloc n'est pas réintroductible côté builder.

2. **Le sentinel `TypeId(0)` est respecté** (CONV-025) : `lower_named_alloc`/
   `struct_init` passent par `lookup_type_or_err`/`try_instantiate` et émettent
   `make_error` plutôt que de minter `TypeId::new(0)`. (Les `TypeId::new(0)` des
   tests sont autorisés.)

3. **La borne `program.types.get(ty_id.0 as usize)`** pour le test
   `is_abstract` (`allocation.rs:90-95`) est bien *bounds-checked* (`.get`, pas
   d'index direct) — tolère un `ty_id` résolu mais non encore enregistré.

4. **Le négatif littéral est rejeté** partout où un littéral est attendu :
   `array_repeat_with_target` (`*n >= 0`, sinon `array_repeat_non_const` dont le
   message dit « non-negative integer literal »), `const_count` (`>= 0`).

5. **Le double seuil stack** (`STACK_ARRAY_MAX_COUNT=64` ET
   `STACK_ARRAY_BYTES_THRESHOLD=512`) est cohérent avec l'invariant
   `const _: () = assert!(STACK_ARRAY_BYTES_THRESHOLD <= STACK_ALLOC_BYTES_MAX)`
   (`limits.rs:166`) : la promotion littérale du builder est un sous-ensemble
   strict du stack-alloca d'`alloc_routing`. Pas de drift de tier.

6. **Le `match shape` de `lower_named_alloc`** est exhaustif (3 variants, pas de
   `_`) — CONV-003 respecté.

---

## Findings

### F-1 — `new Foo<T>()` sur un type générique inconnu : aucun diagnostic (chemin silencieux)
**Sévérité : S2 (bug logique / diagnostic manquant).**

**Le fait.** Dans `lower_named_alloc`, le chemin non-générique passe par
`lookup_type_or_err` qui **émet E0014** sur miss ; le chemin générique passe par
`try_instantiate` :

```rust
// allocation.rs:63-84
let resolved: Option<TypeId> = if generic_args.is_empty() {
    ctx.lookup_type_or_err(class_name, span)          // ← émet E0014 sur miss
} else {
    match stdlib_class::try_instantiate(ctx, class_name, generic_args, span) {
        Some(HirType::User(id)) => Some(id),
        Some(HirType::HeapOwned(inner)) => match *inner { HirType::User(id) => Some(id), _ => None },
        _ => None,                                     // ← Error OU None confondus
    }
};
let Some(ty_id) = resolved else {
    ctx.walk_args_for_errors(args);
    return ctx.make_error(span, HirType::Unit);        // ← silencieux si None sans diag
};
```

Or `try_instantiate_inner` retourne `None` **sans émettre de diagnostic** quand
le nom n'est ni dans `naming.ids` ni dans `stdlib_meta`
(`instantiate/mod.rs:139-142`, le `else => None` après `find_class_any_module`).
Conséquence : `new Inexistant<i32>(...)` ne produit **aucun** message « undefined
type », contrairement à `new Inexistant(...)`. L'utilisateur n'a qu'un éventuel
cascade en aval, ou rien.

**Pourquoi c'est un risque.** Asymétrie de diagnostic : une faute de frappe sur
un type générique passe sous le radar du front-end. C'est exactement le genre de
trou qui transforme une erreur source claire en « le programme ne compile pas, on
ne sait pas pourquoi ». Le `_ => None` mélange aussi deux cas distincts (`Error` =
diag déjà émis ; `None` = pas encore diagnostiqué) — le commentaire l'affirme
(« Both Error … and None … fail silently ») mais c'est précisément faux pour
`None`.

**Correction proposée (iso-sémantique pour les programmes valides).** Dans le bras
`else` (résolution échouée du cas générique), distinguer `Some(Error)` de `None`
et, pour `None`, émettre le même `undefined_type` que le chemin non-générique :

```rust
} else {
    match stdlib_class::try_instantiate(ctx, class_name, generic_args, span) {
        Some(HirType::User(id)) => Some(id),
        Some(HirType::HeapOwned(inner)) => match *inner {
            HirType::User(id) => Some(id),
            _ => None,
        },
        Some(HirType::Error) => None,            // diag déjà émis : rester silencieux
        _ => {                                   // template introuvable : diagnostiquer
            ctx.err(SemanticError::undefined_type(class_name, span));
            None
        }
    }
};
```

Les programmes valides ne changent pas (le chemin succès est intact) ; seuls les
programmes déjà fautifs gagnent un message. Vérifier qu'aucun `compile_fail`
existant ne comptait exactement 0 erreur sur ce chemin (improbable). Ajouter un
test `new Ghost<i32>()` ⇒ `errors.len() == 1`.

---

### F-2 — `malloc<T>(0)` / `malloc<T>(-1)` littéral : abort runtime au lieu d'une erreur de compilation, et doc codegen fausse
**Sévérité : S3 (dette / diagnostic tardif + doc drift).**

**Le fait.** `malloc` (`allocation.rs:307-342`) ne valide **que** l'intégralité du
type du compte :

```rust
if !count_hir.ty.is_integer() && !matches!(count_hir.ty, HirType::Unit | HirType::Error) {
    ctx.err(SemanticError::malloc_count_not_integer(&found, count_hir.span));
}
```

Un compte **littéral non-positif** (`malloc<i32>(0)`, `malloc<i32>(-1)`) n'est pas
rejeté en sema. `decide_malloc_array` (`strategy.rs:216`) lui stampe
`MallocRuntimeCheck::RequireNonZero`, et codegen émet le garde `count > 0` qui
**abort à l'exécution**. Pourtant la valeur est connue à la compilation.

Pire, le module codegen documente l'inverse de la réalité :

```rust
// malloc_array.rs:14   "Sema rejects literal-non-positive counts."
// malloc_array.rs:21   "sema already rejects literal-zero/negative"
```

C'est faux : sema ne rejette **que** le non-entier. (Le rejet littéral existe pour
`array_repeat` via `array_repeat_non_const`, pas pour `malloc`.)

**Pourquoi c'est un risque.** (a) Une erreur connue à la compilation est repoussée
en panique runtime — UX dégradée et incohérente avec `T[N]` qui, lui, rejette en
sema. (b) La doc codegen ment (CONV-031/035 : la doc doit décrire l'état réel) ;
un futur mainteneur qui « optimise » en supprimant le garde runtime en se fiant à
ce commentaire réintroduit un `malloc(0)`/négatif non gardé → allocation poubelle
puis segfault à l'accès. C'est un piège de sûreté mémoire latent porté par un
commentaire faux.

**Correction proposée (iso-sémantique côté comportement observable des programmes
valides).** Deux volets, indépendants :

1. **Aligner la doc sur la réalité** (zéro risque) : remplacer les deux phrases de
   `malloc_array.rs` par « Sema rejette le compte non-entier ; un compte
   littéral nul/négatif n'est pas un littéral spécialisé en sema et tombe sous le
   garde runtime `count > 0` (RequireNonZero) ». Hors-périmètre strict (fichier
   codegen) mais c'est la moitié de ce finding.
2. **Optionnel, recommandé** : émettre une erreur sema dédiée pour un littéral
   `<= 0` dans `malloc`, par symétrie avec `array_repeat`. Ce **change** le
   comportement observable (compile-fail au lieu d'abort runtime) — donc à faire
   seulement avec accord explicite et un nouveau `compile_fail`, ce n'est pas
   strictement iso-sémantique. À défaut, garder (1) seul.

---

### F-3 — `malloc<T>(count)` : aucune garde sur un élément non-stockable / de taille nulle (`Unit`, `Error` réifiés)
**Sévérité : S3 (cas-limite, durcissement).**

**Le fait.** `malloc` résout `elem = resolve_type(ctx, target, span)` puis émet
`MallocArray { elem, .. }` typé `HeapOwned<elem>` **sans vérifier** que `elem` est
un type ayant une représentation de stockage. Si `target` se résout en `Unit`
(p.ex. via un alias mal formé) ou un type sans taille, le builder produit un
`MallocArray` que codegen devra rejeter via `MALLOC_ARRAY_UNSIZED_ELEMENT`
(`malloc_array.rs:172`) — un *internal error* de codegen, pas un diagnostic
front-end ciblé.

**Pourquoi c'est un risque.** Le contrat « sema décide, codegen transcrit »
(CONV-001) veut que codegen ne *rejette* pas une forme que sema aurait pu écarter
en amont avec un E0xxx lisible. Un `internal_err` codegen sur entrée utilisateur
est une fuite de responsabilité de couche : l'utilisateur voit un message interne
au lieu de « malloc d'un type sans taille ». Le risque mémoire est nul (codegen
échoue proprement), mais c'est de la dette de couche + un message médiocre.

**Correction proposée (iso-sémantique).** Dans `malloc`, après `resolve_type`,
court-circuiter les éléments non-stockables avec un diagnostic et un
`make_error`, à la manière de `malloc_count_not_integer`. Conserver le passage
pour `Unit | Error` (sentinelles post-erreur, pas de cascade). Concrètement :
réutiliser la même classification que `storage_size_bytes`/`peel` connaît déjà —
si `elem` n'est ni primitif, ni `User`, ni pointeur/array storable, émettre une
erreur dédiée. Comportement des programmes valides inchangé.

---

### F-4 — `array_init` fige le type du tableau sur le **premier** élément, sans préférer un élément plus large
**Sévérité : S3 (cas-limite ergonomique, déjà documenté comme best-effort).**

**Le fait.** `array_init` (`collections.rs:23-36`) prend
`elem_ty = hir_elems.first()` puis vérifie l'assignabilité des suivants **vers**
ce premier type. `[0, 1_000_000_000_000]` : le `0` littéral se résout `i32`,
l'array devient `[i32]`, et le `i64` suivant déclenche `array_heterogeneous`
alors que l'intention est `[i64]`. L'ordre des éléments change le succès.

**Pourquoi c'est un risque.** Surface d'erreur dépendante de l'ordre =
diagnostics surprenants. C'est explicitement annoté « best-effort … A later pass
can sharpen this » (module header) — donc connu et assumé. Je le liste pour le
calibrage, pas comme régression.

**Correction proposée.** Hors consolidation stricte (c'est une amélioration
d'inférence, donc *feature*). À NE PAS toucher dans ce sprint. Noté pour le
ledger `remaining.md` : « élargir le type d'array littéral au join des éléments
plutôt qu'au premier ».

---

### F-5 — Doc de module `collections.rs` obsolète : « None of these need scope or type resolution »
**Sévérité : S4 (commentaire trompeur — CONV-031/035).**

**Le fait.** L'en-tête `//!` de `collections.rs:1-7` affirme :

> « None of these need scope or type resolution beyond what their children
> already provide. »

Or `index_access` **résout** le shape SIMD (`vec_shape`), **appelle**
`bounds::check_index_access` (politique de garde lue par codegen), et
`array_repeat_with_target` **threade le type d'élément déclaré** et émet des
diagnostics. La phrase décrivait une version antérieure réduite à
`array_init`/`tuple_init`.

**Pourquoi c'est un risque.** Un lecteur (humain ou LLM) qui se fie au `//!`
sous-estime ce que fait le fichier (bounds-check, SIMD, retype de littéral) — la
doc ment sur le rôle pipeline, ce que CONV-030/035 interdisent.

**Correction proposée (iso-sémantique, doc seule).** Réécrire le `//!` au présent
intemporel : « Littéraux composés et accès indexé. `array_init`/`tuple_init`
propagent le type de leurs enfants ; `array_repeat` choisit en amont entre
promotion stack (littéral, petit, sans effet de bord) et repli tas ;
`index_access` route l'extraction de voie SIMD, vérifie l'intégralité de
l'index et stampe la politique de borne (`BoundsCheckPolicy`) que codegen lit. »

---

### F-6 — `array_repeat` : pas de test unitaire pour la borne exacte des seuils stack/heap
**Sévérité : S4 (lacune de test — CONV-032/033).**

**Le fait.** Les tests couvrent count=3 (stack), 2_000_000 (heap), non-primitif
(heap), 1024 (heap), targets f32/i8, count non-littéral. **Aucun** test ne pince
les bornes :
- `count == STACK_ARRAY_MAX_COUNT (64)` avec `total == STACK_ARRAY_BYTES_THRESHOLD`
  ⇒ doit rester stack (`<=`).
- `count == 65` OU `total == 513` ⇒ doit basculer heap.
- compte présent mais valeur **non side-effect-free** (p.ex. un appel) avec petit
  count ⇒ doit rester heap malgré le petit count (le `is_side_effect_free` est le
  troisième garde, jamais testé isolément).

**Pourquoi c'est un risque.** Les seuils sont la frontière entre une `alloca`
synthétisée et un `malloc`. Une régression d'un `<=` en `<` (ou l'inverse)
modifierait silencieusement le tier mémoire sans casser un seul test — exactement
le genre de dérive que le double seuil est censé verrouiller. Le garde « effet de
bord » est non testé alors qu'il protège la sémantique (cloner N fois une valeur
impure changerait le nombre d'évaluations observées).

**Correction proposée (iso-sémantique, tests seuls).** Ajouter dans le module
tests de `collections.rs` :
- `array_repeat_at_count_threshold_stays_stack` (count=64, élément 8 octets →
  total=512, doit donner `ArrayInit`).
- `array_repeat_above_count_threshold_is_heap` (count=65).
- `array_repeat_above_bytes_threshold_is_heap` (élément assez large pour franchir
  512 sous count ≤ 64).
- `array_repeat_with_impure_fill_stays_heap` (valeur = appel/identifiant → reste
  `ArrayRepeat`). Note : `is_side_effect_free` ne reconnaît que les littéraux,
  donc tout non-littéral suffit.

---

### F-7 — Duplication de l'unpack `HeapOwned(User(id))` entre `lower_named_alloc` et `instantiate::class_or_handle_type_id`
**Sévérité : S4 (dette mineure, SSOT).**

**Le fait.** `lower_named_alloc` (`allocation.rs:72-79`) ré-implémente la
réduction « `HirType` d'instanciation → `TypeId` nu » :

```rust
Some(HirType::User(id)) => Some(id),
Some(HirType::HeapOwned(inner)) => match *inner { HirType::User(id) => Some(id), _ => None },
```

alors que `instantiate/mod.rs:69-76` contient exactement la même logique
(`HirType::User(id) => Some(*id)` / `HeapOwned(inner) => …`). Deux copies de la
même règle de pelage = canal de dérive si la forme retournée par
`try_instantiate` évolue (p.ex. ajout d'un wrap `HeapShared` pour un futur
`new shared Box<T>()`).

**Pourquoi c'est un risque.** Si un jour `wrap_class_or_handle` enveloppe
autrement, seul l'un des deux sites est mis à jour → le site d'allocation
retombe en `None` silencieux (et, avec F-1 non corrigé, sans diagnostic). C'est
un futur bug logique latent par duplication.

**Correction proposée (iso-sémantique).** Exposer dans `instantiate` un helper
`pub(in crate::hir_builder) fn instantiated_type_id(t: &HirType) -> Option<TypeId>`
(la logique des lignes 69-76, déjà présente) et l'appeler depuis
`lower_named_alloc` au lieu de réécrire le `match`. Un seul point de vérité pour
la réduction `HirType → TypeId` d'instanciation.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression correctif | Iso-sémantique ? |
|---|---|---|---|---|---|
| F-1 | `new Foo<T>()` type générique inconnu : aucun diagnostic | `allocation.rs:63-84` | **S2** | très faible | oui (programmes valides) |
| F-2 | `malloc<T>(0/-1)` littéral non rejeté + doc codegen fausse | `allocation.rs:307-325`, `malloc_array.rs:14,21` | S3 | nul (doc) / le rejet sema serait non-iso | partiel : volet doc oui |
| F-3 | `malloc<T>` élément non-stockable → internal_err codegen, pas E0xxx | `allocation.rs:313-341` | S3 | faible | oui |
| F-4 | `array_init` fige le type sur le 1er élément | `collections.rs:23-36` | S3 | n/a (à ne pas toucher) | non (feature) → ledger |
| F-5 | `//!` `collections.rs` obsolète/trompeur | `collections.rs:1-7` | S4 | nul (doc) | oui |
| F-6 | Pas de test des bornes exactes stack/heap + garde impureté | `collections.rs` tests | S4 | nul (tests) | oui |
| F-7 | Duplication de l'unpack `HeapOwned(User)` → SSOT | `allocation.rs:72-79` vs `instantiate/mod.rs:69-76` | S4 | faible | oui |

**Priorité d'action recommandée :** F-1 (diagnostic manquant, vrai trou
utilisateur) → F-2 volet doc (piège mémoire latent porté par un commentaire faux)
→ F-7 (dette de dérive qui aggrave F-1) → F-3 → F-5/F-6 (doc + tests). F-4 part au
ledger `remaining.md`, hors consolidation.

**Conclusion sûreté mémoire.** Aucun finding S1. Le périmètre est propre côté
pointeurs/alloc/free : le builder ne calcule aucune taille brute, délègue le
produit `count*sizeof` à des chemins gardés (saturating en sema, intrinsics
overflow + `RequireNonZero` en codegen), respecte le sentinel `TypeId(0)` et les
accès `program.types` sont bounds-checked. Le risque résiduel est *latent* et
documentaire (F-2 : un commentaire faux qui inviterait à retirer un garde),
non actif.
