# Audit — `axle_codegen::hir_codegen::aggregates` (+ `aggregates/array`)

**Thématique** : lowering des agrégats — structs/tuples/arrays/enums, layout
mémoire, GEP de champ, init partielle, alignement, pairing alloc/dealloc.
**Sévérité dominante** : S2 (un canal de dérive latent sema↔codegen sur le
choix d'allocateur — risque de mismatch désallocateur, donc corruption de
tas si la dérive se concrétise).
**Risque de régression des corrections proposées** : faible. La correction
principale (faire descendre la stratégie stampée dans les helpers d'alloc)
est strictement iso-sémantique tant que sema et codegen restent d'accord
aujourd'hui ; elle supprime simplement le canal par lequel ils pourraient
diverger demain. Les autres findings sont des durcissements de tests et de
documentation sans effet sur l'IR émise.

Périmètre lu intégralement :
`aggregates/{mod.rs, tuple.rs, enum_ctor.rs, this_expr.rs, scoped_path.rs}`,
`aggregates/array/{mod.rs, init.rs, repeat.rs, alloc.rs, fill.rs}`.
Fichiers couplés lus en appui (hors périmètre, cités pour la comparaison) :
`hir_codegen/array_storage.rs`, `hir_codegen/types.rs`,
`hir_codegen/decl_types.rs`, `hir_codegen/alloc/stack.rs`,
`hir_codegen/mem/malloc_array.rs`,
`axle_sema/hir_analyses/alloc_routing/strategy.rs`.

---

## Finding 1 — `array_repeat` re-dérive le tier huge/libc au lieu de lire la stratégie stampée (CONV-001)

### Le fait

`array_repeat` reçoit la stratégie finale stampée par sema mais, pour les
paires calloc et malloc, **jette l'information du tier huge/libc** : il
regroupe deux variantes distinctes et délègue à un helper qui re-décide
tout seul.

`aggregates/array/repeat.rs:52-67` :

```rust
HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
    // try_calloc_buffer internally routes between libc calloc
    // and huge_calloc on the same threshold sema used …
    let buffer = try_calloc_buffer(cg, elem_storage_ty, count_v)? …
}
HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
    // malloc_array_buffer internally routes between
    // malloc and huge_alloc on the same threshold sema used.
    let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
    …
}
```

`try_calloc_buffer` (`aggregates/array/alloc.rs:103-121`) et
`malloc_array_buffer` (`alloc.rs:215`) ne prennent **aucun** paramètre de
stratégie ; ils re-calculent eux-mêmes le tier :

```rust
let total_bytes = count_const.saturating_mul(elem_size);
let (callee_sym, callee_fn) = if should_use_huge_allocator(total_bytes) { … }
```

où `should_use_huge_allocator(total_bytes)` (`alloc.rs:172`) lit
`HUGE_PAGE_MIN_BYTES`.

### Pourquoi c'est un risque ou un bug

C'est exactement le pattern interdit par CONV-001 (« codegen ne dérive
aucun fait du shape HIR ; le fait est stampé par sema et lu sur le champ »).
La gravité est ici concrète et mémoire :

- Sema stampe `HugeCalloc`/`HugeAlloc` **et** appose le `DropArray` /
  `ArrayBufferDrop { huge_size: Some(total) }` correspondant
  (`alloc_routing/strategy.rs:91-101`). Le scope-exit free libère donc le
  buffer via `__axle_runtime_huge_free` (munmap sur Linux) pour le tier
  huge, et via `libc::free` pour le tier libc — **le désallocateur est
  choisi sur la stratégie stampée**.
- Côté allocation, codegen **ne lit pas** la stratégie : il re-décide
  huge-vs-libc à partir d'un produit `count * sizeof` recalculé localement.
- Les deux côtés sont d'accord *aujourd'hui* uniquement par coïncidence
  des tables : sema utilise `value.ty.storage_size_bytes()` +
  `checked_mul` ; codegen utilise `static_size_bytes(elem_storage_ty)` +
  `saturating_mul`. Le jour où l'une des deux tables de tailles évolue (un
  nouveau type scalaire, un changement d'arrondi, un élément non couvert
  par `static_size_bytes` qui renverrait `None` et ferait basculer la
  branche), codegen peut allouer en libc-calloc un buffer que le free
  libérera par munmap → **deallocator mismatch = corruption de tas
  silencieuse**, sans aucun diagnostic.

Le voisin direct fait déjà bien les choses : `mem/malloc_array.rs`
(`emit_buffer_alloc`, lignes 89-122) **lit** `strategy` et `match`e dessus
sans wildcard, précisément pour éviter ce mismatch — sa doc le dit
mot pour mot (« Allocating such a buffer with libc `malloc` while freeing
it with `munmap` is a deallocator mismatch — silent heap corruption … reads
the stamped tier (CONV-001) rather than re-deriving it from the size »).
Le chemin `aggregates/array` est l'incohérent du lot.

### Correction / durcissement proposé (iso-sémantique)

Faire descendre la stratégie stampée dans les helpers d'alloc et brancher
dessus, à l'image de `emit_buffer_alloc` :

1. `try_calloc_buffer(cg, elem_ty, count_v, use_huge: HugeChoice)` (ou
   recevoir directement `strategy: HirAllocStrategy`) : le booléen
   huge/libc vient de la variante stampée (`HugeCalloc` ⇒ huge,
   `LibcCalloc` ⇒ libc), pas de `should_use_huge_allocator`.
2. Idem pour `malloc_array_buffer` sur la paire `HugeAlloc`/`LibcMalloc`.
3. Dans `repeat.rs`, dé-grouper les bras `LibcCalloc`/`HugeCalloc` et
   `LibcMalloc`/`HugeAlloc` pour passer le choix explicite (ou passer
   `strategy` tel quel).
4. Supprimer `should_use_huge_allocator` du chemin agrégats une fois qu'il
   n'a plus d'appelant, ou le réserver aux sites qui n'ont pas de
   stratégie stampée. Conserver `HUGE_PAGE_MIN_BYTES` comme SSOT partagée
   (il vit déjà dans `axle_common::limits` et est ré-exporté via
   `abi::symbol` — pas de duplication, OK).

Comportement identique aujourd'hui (les choix coïncident), mais le canal de
dérive est fermé : codegen transcrit la décision de sema au lieu de la
re-prendre. À noter : `uninit_ok` (`repeat.rs:35`) appelle aussi
`malloc_array_buffer` et hérite donc de la même correction.

### Sévérité

**S2** (dérive architecturale CONV-001 à conséquence mémoire ; latente
aujourd'hui, S1 si la dérive se concrétise).

### Statut au 2026-07-04 — RÉSOLU

La correction proposée est landée telle quelle :
- `try_calloc_buffer` prend `tier: HugeChoice` (`alloc.rs:107-112`) et
  `malloc_array_buffer` prend `tier: HugeChoice` (`alloc.rs:219-224`) ;
  le branchement huge/libc lit ce paramètre (`alloc.rs:137-145`,
  `alloc.rs:241`), plus aucun recalcul local du tier.
- `repeat.rs` traduit la variante stampée via `malloc_tier` /
  `calloc_tier` (`repeat.rs:97-126`, matchs exhaustifs sans wildcard
  de comportement par défaut silencieux) et la passe aux helpers
  (`repeat.rs:40`, `repeat.rs:66-67`, `repeat.rs:75`).
- `should_use_huge_allocator` n'existe plus (grep zéro occurrence dans
  `crates/`).
- Le doc-comment de `HugeChoice` (`alloc.rs:29-43`) et le `//!` de
  `alloc.rs:13-16` documentent l'invariant CONV-001.
- Verrouillé par tests : `test_array_repeat_huge_calloc_uses_huge_allocator`
  (`aggregates/mod.rs:485`) et `test_array_repeat_huge_alloc_uses_huge_allocator`
  (`aggregates/mod.rs:508`).

---

## Finding 2 — `array_repeat` lower toujours la valeur de remplissage, même en `uninit_ok`

### Le fait

`aggregates/array/repeat.rs:28-38` :

```rust
let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&value.ty)?;
let count_v = cg.lower_expr(count)?.into_int_value();
let v_raw = cg.lower_expr(value)?;
let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

if uninit_ok {
    let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
    return Ok(buffer.into());
}
```

Quand `uninit_ok` est vrai (sema a prouvé que le buffer est entièrement
réécrit avant lecture), `v_raw` / `v` sont calculés puis jamais utilisés.

### Pourquoi c'est un risque ou un bug

Pas un bug de sûreté : lower l'expression `value` préserve ses effets de
bord, donc c'est sémantiquement neutre, et LLVM DCE l'IR morte si `value`
est pure. Mais c'est de l'IR superflue émise systématiquement sur le
chemin `uninit_ok` (la valeur de remplissage est par définition inutile
puisqu'on ne remplit pas), et le `widen_to_storage` qui suit est du travail
gaspillé. C'est aussi légèrement trompeur : on prépare une valeur de fill
sur un chemin qui ne remplit rien.

### Correction / durcissement proposé (iso-sémantique)

Déplacer le lowering de `value`/`widen_to_storage` **après** le
court-circuit `uninit_ok`, et ne le faire que dans les bras qui consomment
réellement la valeur (StackAlloca, Libc/Huge-Malloc). Si l'on veut
conserver d'éventuels effets de bord de `value` même en `uninit_ok` (cas où
sema autoriserait un `value` impur), alors lower `value` sans `widen` et
laisser le résultat inerte — mais le plus probable est que sema ne stampe
`uninit_ok` que sur des `value` triviaux ; à vérifier côté
`alloc_routing::uninit_alloc` avant de retirer l'évaluation. Par prudence
iso-sémantique stricte : garder `cg.lower_expr(value)` (effets de bord),
retirer seulement le `widen_to_storage` du chemin `uninit_ok`.

### Sévérité

**S4** (bruit IR / micro-inefficacité, sans effet observable).

### Statut au 2026-07-04 — RÉSOLU

Le court-circuit `uninit_ok` précède désormais le lowering de la valeur
de fill : `repeat.rs:39-42` retourne avant tout `lower_expr(value)` /
`widen_to_storage`, déplacés en `repeat.rs:44-47` (uniquement sur les
bras qui consomment la valeur). Le commentaire `repeat.rs:31-38`
documente pourquoi c'est iso-sémantique (la passe sema `uninit_alloc`
ne flippe `uninit_ok` que sur un littéral zéro-byte sans effet de
bord). Test : `test_array_repeat_uninit_huge_skips_fill`
(`aggregates/mod.rs:561`).

---

## Finding 3 — `try_calloc_buffer` n'attache pas `dereferenceable_or_null` (asymétrie avec le malloc)

### Le fait

`malloc_array_buffer` attache `align` **et** `dereferenceable_or_null(total)`
sur le retour (`alloc.rs:224-225`, `245-246`). `try_calloc_buffer`
n'attache que `align` (`alloc.rs:128`), jamais `dereferenceable_or_null`,
alors que le total `count_const * elem_size` est connu statiquement à cet
endroit (il est déjà calculé en `total_bytes`, `alloc.rs:103`).

### Pourquoi c'est un risque ou un bug

Pas de bug : c'est une optimisation manquée. L'attribut renseigne LLVM sur
le nombre d'octets adressables (ou null), ce qui débloque hoisting de loads
et vectorisation. Le calloc le mériterait autant que le malloc, et le total
est déjà sous la main.

### Correction / durcissement proposé (iso-sémantique)

Dans `try_calloc_buffer`, après `attach_alloc_align`, appeler
`attach_dereferenceable(cg, site, total_bytes)` (la fonction existe déjà,
`alloc.rs:157`). Strictement additif sur les attributs, aucun changement de
sémantique runtime.

### Sévérité

**S4** (optimisation manquée, parité d'attributs).

### Statut au 2026-07-04 — RÉSOLU

`try_calloc_buffer` attache désormais `dereferenceable_or_null` :
`attach_dereferenceable(cg, site, total_bytes)` (`alloc.rs:156`), juste
après `attach_alloc_align` (`alloc.rs:151`), avec le commentaire de
parité malloc (`alloc.rs:152-155`). Le chemin huge-malloc l'attache
aussi (`alloc.rs:250`).

---

## Finding 4 — Lacunes de tests unitaires sur les chemins agrégats

> **Résolution partielle (2026-07-03) — l'item resté ouvert est clos.** Le test
> de la garde d'overflow sur compte dynamique est landé :
> `malloc_array_dynamic_count_emits_overflow_guard`
> (`crates/axle_codegen/src/hir_codegen/mem/tests.rs:312`) vérifie qu'un
> `malloc<T>(n)` à compte non constant émet les intrinsics checked
> (`@llvm.umul.with.overflow.i64` / `@llvm.uadd.with.overflow.i64`) et le trap,
> au lieu d'un `mul`/`add` nu qui wraperait vers une allocation sous-dimensionnée.
> C'était le finding ouvert de ce rapport dans l'index sprint-08.

### Le fait

Couverture actuelle :
- `tuple_access` → testé (`mod.rs:tuple_access_lowers_to_extractvalue`).
- `scoped_path` → bien testé (index, distinction de variantes).
- `enum_ctor` → bien testé (round-trip payload + nullary memset).
- `array_repeat` → testé pour StackAlloca et LibcCalloc.

Non testés :
- `tuple_init` (le chemin alloca + `build_struct_gep` + load) — aucun test
  direct ; seul `tuple_access` exerce indirectement la construction.
- `array_init` (`[a, b, c]`) — aucun test : ni le slot-by-slot GEP `[0, i]`,
  ni le `widen_to_storage` du `Bool` (le seul cas où storage ≠ SSA), ni le
  cas vide `[]`.
- `array_repeat` chemins `LibcMalloc` (memset fast path **et** boucle
  `arr.fill.body` ouverte pour un fill non-réplicable) et `HugeAlloc` /
  `HugeCalloc`.
- `emit_loop_fill` (chemin de remplissage par boucle) — jamais exercé.
- Le garde d'overflow `emit_checked_total_bytes` (compte dynamique) — pas de
  test du `abort` sur produit qui déborde.
- Aucun cas d'erreur exercé sur ce périmètre (CONV-033 : chaque unité doit
  couvrir au moins un cas d'erreur). Ex. : `ARRAY_REPEAT_UNEXPECTED_STRATEGY`
  (les bras `SharedAlloc`/`ArenaBump`/`StdlibFfiHandle`),
  `MALLOC_ARRAY_UNSIZED_ELEMENT`.

### Pourquoi c'est un risque ou un bug

Le chemin `array_init` avec `Bool` est précisément celui où une régression
de `widen_to_storage` produirait un store i1 dans un slot i8 (ou
l'inverse) — un mismatch de type que `module.verify()` attrape, mais que
seul un test ferait remonter. Le chemin boucle de fill et le garde
d'overflow sont les zones les plus à risque mémoire et sont les moins
couvertes.

### Correction / durcissement proposé (iso-sémantique)

Ajouter, sur le modèle des tests existants (compile→`verify`→assert sur
l'IR) :
- `test_array_init_bool_widens_to_i8_storage` : `[true, false]` doit
  produire des `store i8` dans un `[2 x i8]`.
- `test_array_init_i32_stores_each_slot` : assert sur les GEP `[0, i]`.
- `test_array_repeat_malloc_nonreplicable_uses_fill_loop` : un fill non
  byte-réplicable au-dessus du seuil stack doit émettre `arr.fill.body`.
- `test_array_repeat_huge_uses_huge_allocator` (verrouille le Finding 1 :
  un `HugeCalloc`/`HugeAlloc` stampé doit appeler `__axle_runtime_huge_*`).
- `test_malloc_array_dynamic_overflow_aborts` : garde le trap du produit.
  **Fait (2026-07-03)** sous le nom `malloc_array_dynamic_count_emits_overflow_guard`
  (`hir_codegen/mem/tests.rs:312`).
- Cas d'erreur : `array_repeat` avec une stratégie `ArenaBump` doit rendre
  `ARRAY_REPEAT_UNEXPECTED_STRATEGY`.

### Sévérité

**S3** (dette de tests ; CONV-032/033).

### Statut au 2026-07-04 — RÉSOLU (en totalité)

Chaque lacune listée est couverte sur HEAD (`aggregates/mod.rs` sauf
mention) :
- `array_init` : `test_array_init_i32_stores_each_slot` (mod.rs:663) et
  `test_array_init_bool_widens_to_i8_storage` (mod.rs:693).
- `tuple_init` : `test_tuple_init_allocas_and_stores_fields` (mod.rs:736).
- Boucle de fill (`emit_loop_fill`) :
  `test_array_repeat_malloc_nonreplicable_uses_fill_loop` (mod.rs:533).
- Tiers huge : `test_array_repeat_huge_calloc_uses_huge_allocator`
  (mod.rs:485), `test_array_repeat_huge_alloc_uses_huge_allocator`
  (mod.rs:508), `test_array_repeat_uninit_huge_skips_fill` (mod.rs:561).
- Garde d'overflow dynamique :
  `malloc_array_dynamic_count_emits_overflow_guard`
  (`hir_codegen/mem/tests.rs:312`) — déjà acté dans l'encart du
  2026-07-03 ci-dessus.
- Cas d'erreur (CONV-033) :
  `test_array_repeat_arena_strategy_is_internal_error` (mod.rs:585)
  exerce `ARRAY_REPEAT_UNEXPECTED_STRATEGY`.

---

## Axes vérifiés et jugés SAINS (pour calibrer et éviter une « correction » destructrice)

Ces points ont été examinés ligne à ligne et ne nécessitent **aucune**
modification :

- **Layout d'enum / GEP de champ de variante** (`enum_ctor.rs` +
  `decl_types.rs::enum_body`/`union_storage`) : le `storage` est dimensionné
  à la plus grande variante (`max_size`/`max_align` via `TargetData`), et le
  `variant_st` reconstruit dans `build_enum_value` (`enum_ctor.rs:91`) est
  *exactement* le même `struct_type(&field_tys, false)` que celui mesuré
  dans `enum_body` — une seule source de layout, partagée write/read. Les
  offsets ne peuvent pas dériver. Excellent.
- **Zéroing de l'union avant le tag** (`enum_ctor.rs:65`) : la variante
  nullaire d'un enum à payload zéroe la storage (parité `struct_init`), les
  octets de variante inactive sont déterministes. Testé.
- **`tuple_init` n'applique pas `widen_to_storage`, et c'est correct** : le
  `type_mapper.map(Tuple(...))` mappe chaque champ via `map` (donc `Bool` →
  `i1`, pas `i8` — `types.rs:223-232`), contrairement aux *arrays* qui
  passent par `array_elem_storage_type` (`Bool` → `i8`). Les tuples sont
  donc cohérents i1↔i1 ; appliquer `widen_to_storage` ici serait au
  contraire un **bug** (store i8 dans un slot i1). Ne pas « uniformiser ».
- **`array_init` applique bien `widen_to_storage`** (`init.rs:27-30`) car le
  slot d'array est `i8` pour `Bool` — symétrique avec `narrow_to_hir` à la
  lecture. Correct.
- **GEP de fill loop** (`fill.rs:217`) : `cur` est gardé dans `0..count`
  par `ULT cur, count` juste au-dessus ; le `build_in_bounds_gep` ne sort
  pas du buffer. Le commentaire `// SAFETY:` est concret et exact (CONV-030).
- **Garde d'overflow `count * sizeof`** : la chaîne `try_stack_alloc_buffer`
  (`checked_mul`, `alloc.rs:44`), `malloc_array_buffer` (`checked_mul`,
  `alloc.rs:205`), et le chemin dynamique `emit_checked_total_bytes`
  (`@llvm.umul.with.overflow` + `@llvm.uadd.with.overflow` + abort,
  `mem/malloc_array.rs:193`) couvrent correctement le débordement. Le
  `saturating_mul` de `try_calloc_buffer` ne sert qu'au routage (le size
  réel part en deux arguments séparés à `calloc`, qui gère son propre
  overflow) — acceptable.
- **`byte_replicable_fill_byte`** (`fill.rs:246`) : le rejet de `-0.0`
  (sign bit dans l'octet de tête) est en lockstep avec la version sema
  (`strategy.rs:122`), garantissant que sema ne stampe pas `StackAlloca`
  sur un site que codegen ne peut honorer. Cohérence maintenue, commentée.
- **`scoped_path` / `unwrap_enum_tag` / `wrap_enum_tag`** : transcrivent le
  discriminant stampé sans le re-dériver de la position (CONV-001 respecté,
  `scoped_path.rs:42`), gèrent les deux shapes `{ iN }` / `{ tag, storage }`.
- **Famille panic / unwrap** : zéro `.unwrap()`/`panic!`/`unreachable!`/
  `todo!` en code de production sur tout le périmètre ; tous les `.unwrap()`
  sont dans des modules `#[cfg(test)]` (CONV-021/023 OK). Le seul
  `debug_assert!` (`alloc.rs:55`) est un harnais d'invariant en debug, avec
  message décrivant l'invariant — toléré (CONV-023).
- **Centralisation** : labels via `labels::*` (CONV-006), symboles ABI via
  `axle_common::abi::symbol::{MALLOC, CALLOC, HUGE_*}` (CONV-005), messages
  via `error::msg::*` (CONV-008), seuils via `limits::{STACK_ALLOC_BYTES_MAX,
  HUGE_PAGE_MIN_BYTES}` (CONV-007). Rien de hardcodé trouvé. La chaîne
  abort `"array allocation: size overflow"` est un argument de
  `emit_runtime_guard` (hors site de diagnostic compilateur) — acceptable.
- **Taille des fichiers** : tous ≤ 450 lignes prod (max `mod.rs` 397, mais
  ~310 lignes sont des tests `#[cfg(test)]`). CONV-017 OK.
- **`..Default::default()`** : tous les littéraux `HirFunction` des tests
  l'utilisent (CONV-026 OK).
- **Docs `//!`** : chaque module porte un `//!` situant son rôle pipeline ;
  chaque `pub(...)` porte un doc-comment (CONV-030 OK).
- **Exhaustivité des match de stratégie** : `array_repeat` (`repeat.rs:40`)
  et `emit_buffer_alloc` (`mem/malloc_array.rs:99`) énumèrent toutes les
  variantes `HirAllocStrategy` sans `_` — un nouveau tier cassera la
  compilation (CONV-003 OK). C'est d'ailleurs ce qui rend le Finding 1
  *latent* plutôt qu'actif.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Effort | Risque régression |
|---|---------|---------------|----------|--------|-------------------|
| 1 | `array_repeat` re-dérive huge/libc au lieu de lire la stratégie stampée → canal de mismatch désallocateur (CONV-001) | `aggregates/array/repeat.rs:52-67` ; `alloc.rs:103-121,215` | **S2** (S1 si concrétisé) | Moyen | Faible |
| 2 | Valeur de fill lowerée+widened inutilement en `uninit_ok` | `aggregates/array/repeat.rs:28-38` | S4 | Faible | Faible |
| 3 | `try_calloc_buffer` n'attache pas `dereferenceable_or_null` (asymétrie malloc) | `aggregates/array/alloc.rs:128` | S4 | Faible | Nul |
| 4 | Lacunes de tests : `array_init`/`tuple_init`, fill-loop, malloc/huge, garde overflow, cas d'erreur | périmètre entier | S3 | Moyen | Nul |

**Recommandation** : traiter le Finding 1 en priorité (fermeture du canal
de dérive sema↔codegen, alignement sur le pattern déjà éprouvé de
`mem/malloc_array.rs::emit_buffer_alloc`), puis le Finding 4 (dont un test
verrouille justement le Finding 1). Les Findings 2 et 3 sont des nettoyages
opportunistes.

---

## Re-vérification du 2026-07-04 (HEAD `ad2658d1`)

Les 4 findings sont **RÉSOLUS** sur HEAD — détail et preuves fichier:ligne
dans les encarts « Statut au 2026-07-04 » de chaque finding. Rien ne reste
ouvert sur ce périmètre.
