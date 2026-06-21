# Audit — `axle_codegen` dispatcher d'expressions (`hir_codegen/expr/` + `expr/leaves/`)

**Thématique :** routeur `match &expr.kind` (le seul autorisé hors whitelist CONV-002), exhaustivité sans bras `_` (CONV-003), `HirExprKind::Error → internal_err`, et le contrat « sema décide, codegen transcrit » (CONV-001) appliqué aux lowerers feuilles.

**Sévérité dominante :** S2 (re-dérivation d'un fait que sema a déjà stampé — drift latent, pas de crash immédiat).

**Risque de régression des corrections proposées :** faible. Le finding principal (F1) est une correction iso-sémantique stricte (passer un champ HIR déjà présent au lieu de le recalculer). Les autres sont des durcissements de diagnostic / cohérence sans effet sur l'IR émise.

---

## État sain (calibrage anti-correction-destructrice)

Le périmètre est globalement sain et bien tenu. À conserver tel quel :

- **`dispatcher.rs` est exhaustif et sans bras `_`.** Les 50 variantes de `HirExprKind` (vérifiées une à une contre `axle_hir/src/expr/mod.rs:89-323`) sont toutes nommées ; `HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))` ferme le match (CONV-003 respecté). Ajouter une variante HIR cassera la compilation de codegen, exactement comme voulu.
- **Le dispatcher n'émet aucune IR** : chaque bras route vers un lowerer sibling. Il reste un pur routeur (CONV-002, et la doc `//!` le dit).
- **Le seul `match &expr.kind` hors dispatcher du périmètre** est `args.rs:91` (`array_arg_pointer`), un *unpacker d'adressage* déclaré dans la whitelist CONV-002 (`expr/args.rs`). Légitime.
- **Aucun `_ =>` ne masque une variante `HirExprKind`/`HirStmtKind`.** Les `_ =>` présents (`control.rs:37,82` sur `BasicValueEnum`, `numeric.rs:36,61` sur `HirType`, `match_expr.rs:216,293` sur `BasicValueEnum`, `match_enum.rs:106` sur `HirTypeDef`, `range_value.rs:111`, `rtti.rs:112`) matchent tous des enums *runtime LLVM* ou des `HirTypeDef`, pas un `*.kind` HIR — aucun risque de variante future silencieusement avalée.
- **Zéro `panic!`/`unreachable!`/`todo!`/`.unwrap()` en production** dans le périmètre. Les `unwrap_or_else` (`casts.rs:151`, `rtti.rs:76`, `match_expr.rs:257`) sont des replis sûrs, pas des panics. Les cas « impossibles » remontent en `internal_err(msg::…)` typé (CONV-021/023 respectés).
- **Aucun `Span::dummy()` en production** ; aucun message `format!` multi-ligne inline (les messages passent par `error::msg::*`, CONV-008) ; les labels LLVM passent par `labels::*` (CONV-006) ; le header de string utilise `axle_common::limits::STRING_HEADER_SIZE` (CONV-007).
- **Gestion des terminateurs précoces soignée** : `diamond.rs` / `control.rs` (ternary/if/`??`) et `match_expr.rs` testent `current_block_is_terminated()` avant d'ajouter un store+branch ou une incoming au phi — la régression « phi avec un prédécesseur fantôme » est testée (`null_coalesce_rhs_returns_verifies`, `match_arm_with_returning_body_verifies`).
- **`string_literal.rs`** : l'unique `unsafe` (`const_in_bounds_gep`, ligne 99) porte un `// SAFETY:` concret et exact (le payload commence à `STRING_HEADER`, en borne du global). Le tag statique high-bit évite un `free` sur de la donnée read-only. Sain.

---

## Findings

### F1 — `EnumCtor` : le dispatcher jette `variant_index` (stampé par sema) et codegen re-dérive la variante depuis le discriminant (CONV-001)

**Le fait.** Le dispatcher reçoit la variante `EnumCtor` qui porte explicitement `variant_index` (stampé par sema), mais l'ignore via `..` :

```rust
// dispatcher.rs:77-82
HirExprKind::EnumCtor {
    enum_ty,
    discriminant,
    payload,
    ..                       // <-- variant_index délibérément jeté
} => aggregates::enum_ctor(cg, *enum_ty, *discriminant, payload),
```

Du coup, le lowerer de construction doit **retrouver la variante par lui-même** à partir du discriminant, par une recherche linéaire :

```rust
// aggregates/enum_ctor.rs:119-132  (declared_variant_field_types)
variants
    .iter()
    .find(|v| v.discriminant == discriminant)   // re-dérivation du variant
    .map(|v| v.fields.clone())
    .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))
```

Or le **côté lecture** (destructuration de pattern) reçoit, lui, `variant_index` *et* `discriminant`, et utilise l'**index** pour récupérer la disposition de l'union :

```rust
// expr/match_enum.rs:99-110  (variant_field_llvm_types)
let variant = variants
    .get(variant_index as usize)                // sélection par index
    .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
```

Les deux côtés de la *même* union (écriture / relecture) utilisent donc **deux sélecteurs différents** : le constructeur par discriminant (`find`), le lecteur par index (`get`).

**Pourquoi c'est un risque.** C'est précisément la situation que CONV-001 interdit : sema a déjà calculé `variant_index` et l'a stampé sur le nœud HIR ; codegen le recalcule depuis le discriminant. Tant que les discriminants sont uniques par enum (ce que le commentaire en `enum_ctor.rs:118` assume), les deux mécanismes désignent la même variante et l'IR est correcte aujourd'hui — c'est pourquoi je classe S2 et non S1. Mais :
1. C'est un **canal de drift** : si une évolution future autorise des discriminants non uniques, des alias, ou un remapping (ex. `@repr`, dédup de variantes), le côté écriture (`find` par discriminant) et le côté lecture (`get` par index) divergeront silencieusement → la mauvaise disposition d'union → corruption de payload **sans diagnostic**. C'est le coût le plus cher en compilateur.
2. La recherche `find(|v| v.discriminant == d)` est **O(variantes)** à chaque construction, là où `variants.get(index)` est O(1) — recomputation évitable, et asymétrique avec le côté lecture.
3. L'**asymétrie de sélecteur** entre construction et destructuration est en soi une dette : un seul des deux chemins reflète la décision de sema.

**Correction/durcissement proposé (iso-sémantique).** Faire transiter `variant_index` du dispatcher jusqu'au constructeur, et y dériver la disposition par **index** (comme le côté lecture), supprimant la recherche par discriminant :

- `dispatcher.rs` : `aggregates::enum_ctor(cg, *enum_ty, *variant_index, *discriminant, payload)`.
- `aggregates/enum_ctor.rs::enum_ctor` + `build_enum_value` : ajouter le paramètre `variant_index: u32` ; remplacer `declared_variant_field_types(cg, enum_ty, discriminant)` par un accès `variants.get(variant_index as usize)`, exactement comme `match_enum::variant_field_llvm_types`. Le `discriminant` reste utilisé seulement pour écrire le tag (`build_store(tag_ptr, tag_ty.const_int(discriminant, false))`) — ça, c'est une vraie valeur, pas une dérivation.

Résultat : un seul sélecteur (`variant_index`) des deux côtés de l'union, O(1), et la décision de sema lue au lieu d'être recalculée. IR identique (même variante, même tag, même disposition) → aucun changement de comportement observable. Mettre à jour `aggregates/enum_ctor.rs` est hors périmètre strict mais c'est le pendant indispensable de la correction du dispatcher.

**Sévérité : S2.**

---

### F2 — `rtti::collect_descendants` : ordre de la chaîne `OR` non déterministe (itération de `HashMap`)

**Le fait.** `type_check` (`x is T`) construit une chaîne `(tag==c1) || (tag==c2) || …` en itérant les clés d'une `HashMap` sans tri :

```rust
// rtti.rs:91-102
fn collect_descendants(cg: &ProgramCodegen, target: TypeId) -> Vec<TypeId> {
    let mut out = vec![target];
    for &id in cg.indices.class_bases.keys() {   // ordre HashMap = non déterministe
        if id == target { continue; }
        if reaches(cg, id, target) { out.push(id); }
    }
    out
}
```

À comparer avec le chemin sœur `interface_dispatch::implementor_rows`, qui **trie** justement pour fixer l'ordre du `switch` (`rtti.rs` voisin) :

```rust
// interface_dispatch.rs:147
rows.sort_by_key(|(class, _)| class.0);   // ordre déterministe — bonne pratique
```

**Pourquoi c'est un risque.** L'ordre des comparaisons de la chaîne `OR` émise dépend de l'ordre d'itération de la `HashMap`, qui varie d'une exécution à l'autre (random seed de `std::collections::HashMap`). Ce n'est pas un bug de correction (l'`OR` est commutatif, le résultat booléen est identique), mais :
1. **Builds non reproductibles** : deux compilations du même source produisent une IR différente bit-à-bit (et potentiellement un `.o` différent), ce qui casse le caching/diffing et toute comparaison d'artefacts.
2. **Incohérence interne** : le chemin RTTI interface trie pour exactement cette raison ; le chemin RTTI `is` ne le fait pas. Une même garantie (déterminisme) appliquée à un endroit et pas à l'autre est une dette.

**Correction/durcissement proposé (iso-sémantique).** Trier `out` par `TypeId.0` avant de retourner, en miroir de `implementor_rows` :

```rust
let mut out = vec![target];
for &id in cg.indices.class_bases.keys() { … }
out.sort_unstable();         // out: Vec<TypeId>, TypeId: Ord
out
```

Résultat booléen identique, IR déterministe, cohérence avec `interface_dispatch`. Aucun changement de sémantique observable côté programme Axle.

**Sévérité : S3.**

---

### F3 — `into_int_value()` / `into_pointer_value()` non gardés : un mismatch de forme panique inkwell au lieu de remonter une erreur typée

**Le fait.** Plusieurs lowerers convertissent une valeur lowerée directement en supposant sa forme, via les accesseurs panic d'inkwell :

```rust
// control.rs:102
let c = cg.lower_expr(cond)?.into_int_value();        // suppose i1
// logic.rs:20 / 66
let l = cg.lower_expr(lhs)?.into_int_value();          // suppose i1
// interface_dispatch.rs:49-52
let recv_ptr = lowered.first()
    .ok_or_else(|| internal_err(msg::INTERFACE_DISPATCH_NO_RECEIVER))?
    .into_pointer_value();                             // suppose ptr
// match_expr.rs:74
let guard_val = cg.lower_expr(guard)?.into_int_value();
```

`BasicValueEnum::into_int_value` / `into_pointer_value` (et la famille `into_float_value`) **paniquent** (assertion interne inkwell) si la valeur n'est pas de la catégorie attendue.

**Pourquoi c'est un risque.** Sema garantit la forme (cond/guard sont `Bool`, le receiver d'interface est un objet pointeur), donc en compilation sema-propre ces conversions ne paniquent jamais — c'est pourquoi c'est S2 latent et non S1. Mais une régression sema (ou un test/fuzz construisant du HIR à la main, scénario que la base couvre explicitement ailleurs, cf. `casts.rs` « the fuzz harness uncovered every other dispatch flow ») ferait **paniquer le compilateur** au lieu d'émettre un diagnostic — un crash sans message, et l'unwind peut traverser la frontière FFI inkwell. C'est exactement le défaut que CONV-023 combat.

Note de calibrage : ce motif est **la convention de toute la base codegen** (« sema guarantees the shape ») ; il y en a 19 occurrences dans le périmètre. Le contraste notable est que les chemins voisins traitant un receiver potentiellement non-pointeur le font *proprement* avec un `match … => Err(internal_err(…))` (`match_expr.rs:214-219` pour le struct-pattern, `match_expr.rs:291-296` pour le null-pattern, `control.rs:35-40` pour le lhs de `??`). La règle implicite semble être : garder explicitement quand la valeur vient d'une expression utilisateur arbitraire, faire confiance à `into_*` quand sema a typé le nœud comme bool/pointeur.

**Correction/durcissement proposé (iso-sémantique).** Pas de réécriture massive (ce serait du bruit, et la base assume ce contrat). Cibler les deux conversions où le coût d'un guard est nul et le bénéfice maximal, par cohérence avec les voisins déjà gardés :
- `interface_dispatch.rs:52` : remplacer `.into_pointer_value()` par un `match` `BasicMetadataValueEnum::PointerValue(p) => p, _ => Err(internal_err(msg::INTERFACE_DISPATCH_RECEIVER_NOT_PTR))` — exactement le pattern de `match_null_literal`. Le receiver est la pièce la plus susceptible d'avoir été mal formé par un wrap d'argument.
- `control.rs:102` (cond du diamant) et `logic.rs:20/66` : optionnel ; si on veut un filet, factoriser un helper `cg.lower_bool(expr) -> Result<IntValue, CodegenError>` qui garde une fois pour toutes la conversion `i1`, réutilisé par if-expr / ternary / `&&` / `||` / guard de match. Iso-sémantique (même IR sur le chemin sain), supprime 4 panics potentiels et centralise l'attente « ceci doit être un bool ».

**Sévérité : S2** (latent ; aucun crash sur le chemin sema-propre).

---

### F4 — `msg::scoped_path_not_enum` recyclé comme erreur fourre-tout pour cinq causes distinctes

**Le fait.** Dans le destructeur d'enum (`match_enum.rs`), un même message générique sert à signaler des invariants brisés très différents :

```rust
// match_enum.rs
:65   .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?   // user_type absent
:76   .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?   // field_index hors borne
:106  _ => return Err(internal_err(msg::scoped_path_not_enum(enum_ty)))   // type_def pas un Enum
:110  .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?   // variant_index hors borne
```

Le texte rendu est toujours « *ScopedPath namespace TypeId(N) is not an enum* » (`error/msg/exception.rs:50-56`), alors que dans la moitié des cas le type *est* bien un enum (c'est l'index de variante ou de champ qui est hors borne).

**Pourquoi c'est un risque.** Ce sont des `internal_err` (donc des bugs sema↔codegen, pas des erreurs utilisateur), mais quand l'un d'eux se déclenche en debug/fuzz, le message *ment* : « pas un enum » alors que le vrai défaut est un `variant_index` ou `field_index` hors borne. Le diagnostic envoie l'investigation dans la mauvaise direction. C'est une perte de précision, pas un bug d'exécution.

**Correction/durcissement proposé (iso-sémantique).** Ajouter dans `error::msg` deux fabriques précises (texte timeless, CONV-008) et les utiliser aux sites concernés :
- `enum_variant_index_oor(enum_ty, idx)` pour `match_enum.rs:76,110` (et `enum_ctor.rs` côté construction).
- `enum_payload_field_index_oor(enum_ty, idx)` pour le GEP de champ.
Garder `scoped_path_not_enum` uniquement pour les deux sites où le `type_def` n'est réellement pas un `Enum` (`:65` si l'on considère `user_type` absent comme tel, `:106`). Aucune IR ne change ; seul le texte du diagnostic interne gagne en justesse.

**Sévérité : S4.**

---

### F5 — Lacune de test : aucun test unitaire ne couvre le bras `HirExprKind::Error → internal_err`

**Le fait.** Le contrat de fermeture du dispatcher est `HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))` (dispatcher.rs:146), garde-fou central du « codegen ne doit jamais voir un nœud Error dans un programme valide ». Les modules feuilles testent leurs chemins (literals via les tests de `control.rs`/`casts.rs`, etc.), mais **aucun test du périmètre ne vérifie que `HirExprKind::Error` atteignant codegen produit bien une erreur typée** (et non un panic ou un succès silencieux). Idem pour les stubs `stubs::async_block` / `stubs::lambda` : leur contrat « ne doit fonctionner que si le check sema a été contourné » n'a pas de test négatif dans le périmètre. CONV-033 exige un cas d'erreur par unité ; ces unités-là n'en ont pas.

**Pourquoi c'est un risque.** Le jour où quelqu'un remplace par mégarde ce bras par un `_ =>` permissif, ou transforme l'`internal_err` en repli silencieux, aucun test ne devient rouge. Le garde-fou le plus important du dispatcher n'est pas verrouillé par un test.

**Correction/durcissement proposé (iso-sémantique).** Ajouter dans un `#[cfg(test)] mod tests` (par ex. au pied de `dispatcher.rs` ou dans le module feuille adéquat) :
- `test_dispatch_error_node_returns_internal_err` : construire une `HirFunction` qui retourne un `HirExpr::error(...)`, compiler via `compile_hir_to_module`, et asserter `result.is_err()` avec la variante `Internal` portant `msg::HIR_ERROR_REACHED_CODEGEN`. Calque exact du test existant `downcast_is_rejected_as_unsupported` (casts.rs:264) qui assert sur la variante structurée plutôt que sur `format!("{:?}")`.
- `test_dispatch_lambda_node_returns_internal_err` et `test_dispatch_async_block_returns_internal_err` : même forme, pour verrouiller les deux stubs.

Pur ajout de tests, zéro impact sur l'IR.

**Sévérité : S4.**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Axe | Sévérité |
|---|---------|---------------|-----|----------|
| F1 | `EnumCtor` jette `variant_index` ; codegen re-dérive la variante par discriminant (`find` O(n)) — asymétrie avec le côté lecture qui sélectionne par index | `dispatcher.rs:77-82`, `aggregates/enum_ctor.rs:86,119-132` vs `match_enum.rs:99-110` | CONV-001 / drift latent / recomputation | **S2** |
| F3 | `into_int_value()` / `into_pointer_value()` non gardés → panic inkwell sur mismatch de forme (receiver d'interface, cond/guard) | `interface_dispatch.rs:52`, `control.rs:102`, `logic.rs:20,66`, `match_expr.rs:74` | sûreté / CONV-023 (latent) | **S2** |
| F2 | Chaîne `OR` du `is` construite depuis un ordre de `HashMap` non déterministe (builds non reproductibles) ; incohérent avec `interface_dispatch` qui trie | `rtti.rs:91-102` | déterminisme / cohérence | **S3** |
| F4 | `scoped_path_not_enum` recyclé pour 5 causes distinctes (variante/champ hors borne ≠ « pas un enum ») — diagnostic interne trompeur | `match_enum.rs:65,76,106,110` ; `error/msg/exception.rs:50` | diagnostic / précision | **S4** |
| F5 | Aucun test ne verrouille `HirExprKind::Error → internal_err` ni les stubs `lambda`/`async_block` | `dispatcher.rs:146`, `stubs.rs:16-28` | couverture de tests / CONV-033 | **S4** |

**Note de fin.** Le dispatcher lui-même est exemplaire (exhaustif, sans `_`, sans IR, sans panic). Le seul vrai durcissement de fond est F1 : il ferme un canal de drift sema↔codegen tout en supprimant une recherche linéaire, par une correction strictement iso-sémantique (lire le `variant_index` déjà stampé au lieu de le recalculer). F3 mérite au minimum le guard du receiver d'interface. F2/F4/F5 sont de la dette propre, sans urgence.
