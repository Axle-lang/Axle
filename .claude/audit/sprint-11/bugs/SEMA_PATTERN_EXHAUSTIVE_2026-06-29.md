# Bugs — Exhaustivité & réfutabilité des patterns

**Date:** 2026-06-29

**Lens:** BUG HUNT ciblé sur la **soundness de l'exhaustivité et de la réfutabilité** du `match`. On ne traque pas le style ni le lowering par forme (déjà couvert par `SEMA_MATCH_PATTERN_LOWERING_2026-06-29.md`) — uniquement : un `match` accepté comme **exhaustif alors qu'une valeur reste non couverte** (→ chute dans le bloc `unreachable` de codegen = trap/undef/segfault au runtime), une **valeur faussement classée irréfutable** (catch-all fantôme), une **incohérence de bindings d'or-pattern** menant à une lecture non initialisée, et les **faux positifs de non-exhaustivité** (diagnostic émis sur un `match` pourtant total).

Périmètre lu : `crates/axle_sema/src/hir_builder/expr/ctrl/match_expr/{mod.rs,pattern_lower.rs}`, `crates/axle_hir/src/pattern.rs` (`HirPattern` + `matches_any`), `.claude/docs/sema/typing/type-narrowing.md`. Read-only — aucune édition de code, aucun changement du contrat de tests.

---

## Résumé

| Sévérité | Compte | Nature |
|---|---|---|
| **S1** (crash / mémoire / miscompile certain) | **0 ferme** | aucun `.unwrap()`/`panic!`/`unreachable!`/`Span::dummy()`/`TypeId::new(0)` hors `#[cfg(test)]` sur le périmètre (occurrences `mod.rs:259+`, `pattern_lower.rs:366+` toutes dans `mod tests`). |
| **S2** (soundness — exhaustivité fausse, escalade runtime) | **1** (N1) | scrutinee `Nullable<Enum>` : `null` jamais compté comme cas manquant → `match` faussement exhaustif → au runtime `null` ne matche aucun arm et la lecture de discriminant déréférence le pointeur null. |
| **S3** (faux positif diagnostic / réfutabilité incomplète) | **2** (N2, N3) | const-bool en position pattern non comptée pour l'exhaustivité bool ; diagnostic générique pour nullable au lieu de nommer `null`. |
| **S4** (limite de complétude, non bloquant) | **2** (N4, N5) | struct pattern « tous champs implicites » non reconnu irréfutable ; pas de LUB de réfutabilité sur les sous-patterns de struct. |

**Verdict :** NEEDS WORK — **1 trou de soundness d'exhaustivité (N1)** distinct de tout finding du précédent audit match. La cause profonde est commune à plusieurs findings : **`missing_enum_variants` épluche `Nullable` via `peel_user_id` mais la couverture de variantes ignore totalement la valeur `null`** — l'enveloppe nullable est défaite puis oubliée.

**Note de chevauchement** : le trou or-pattern à binding imbriqué (`Some(x) | None` → lecture non initialisée) et le « variant nu = binding catch-all » sont déjà documentés (F1 / F2 de `SEMA_MATCH_PATTERN_LOWERING`). Ils sont rappelés en **Doublons** avec l'angle réfutabilité, sans être recomptés.

---

## Findings

### [S2] — **mod.rs:189-220** (`missing_enum_variants`) + **mod.rs:96-123** (`check_exhaustiveness`)
**Problème.** Pour un scrutinee `Nullable<Enum>` (`Enum?`), `missing_enum_variants` appelle `peel_user_id(scrutinee_ty)` (`pattern_lower.rs:147-153`) qui **traverse récursivement le wrapper `Nullable`** et renvoie l'`enum_id` interne. La couverture est alors calculée uniquement sur les **variantes de l'enum** (`collect_covered_variants`, `mod.rs:224-236`), qui ne connaît que `EnumVariant` et `Or`. La valeur `null` — distincte de toute variante — n'est jamais comptée comme un cas. Donc :

```axle
fn f(c : Color?) {          // Color = enum { Red, Green, Blue }
    match c {
        Color::Red   => ...,
        Color::Green => ...,
        Color::Blue  => ...,  // toutes les variantes couvertes, AUCUN arm `null`
    }                          // → missing_enum_variants renvoie Some([])  → exhaustif
}
```

`check_exhaustiveness` (`mod.rs:105-107`) reçoit `Some(missing)` avec `missing.is_empty()` → branche « enum entièrement couvert » → **aucun diagnostic**. Le `match` est accepté comme total.

**Pourquoi c'est grave.** `null` est une valeur habitable de `Color?`. Au runtime elle ne matche aucun `EnumVariant`, donc l'exécution chute dans le bloc `unreachable` que codegen laisse vif pour un `match` réputé exhaustif (cf. commentaire `mod.rs:93-95` : « An uncovered match leaves the codegen `unreachable` block live at runtime (trap / undef) »). Pire : si l'enum nullable est représenté par un pointeur, le test de tag d'un arm `EnumVariant` **charge le discriminant en déréférençant le pointeur** — sur `null` c'est un **déréférencement de pointeur null → segfault** (escalade S1 au runtime). C'est exactement le scénario que l'exhaustivité est censée rendre impossible. Le code anticipe pourtant `Nullable<Enum>` : `peel_user_id` épluche `Nullable` (`pattern_lower.rs:150`) et le pattern `null` est supporté contre un scrutinee `Nullable` (`pattern_lower.rs:80-86`) — l'asymétrie est que **l'exhaustivité épluche le nullable sans réintroduire `null` comme obligation de couverture**.

Symétrie vérifiée saine : un scrutinee `Bool?` (nullable bool) NE tombe PAS dans ce piège, parce que `is_match_exhaustive` teste `matches!(scrutinee_ty, HirType::Bool)` en **égalité exacte** (`mod.rs:171`) — `Nullable<Bool>` n'est pas `Bool`, donc on retombe sur `missing_enum_variants` (qui renvoie `None` car non-enum) puis sur le diagnostic générique. C'est uniquement le chemin **enum** qui est troué, parce que lui seul épluche le `Nullable`.

**Correction proposée.** Dans `missing_enum_variants` (ou `check_exhaustiveness`), traiter `null` comme une « variante virtuelle » à couvrir dès que `scrutinee_ty` est `HirType::Nullable(_)` : si le scrutinee est nullable et qu'aucun arm non gardé ne couvre `null` (un `HirPattern::NullLiteral`, un `Wildcard`/`Binding` racine, ou une branche d'`Or` irréfutable), ajouter `"null"` à la liste des cas manquants. Concrètement : avant d'éplucher, mémoriser `is_nullable = matches!(scrutinee_ty, HirType::Nullable(_))`; puis, après calcul des variantes manquantes, si `is_nullable && !arms_cover_null(arms)` → pousser `"null"` dans `missing`. Le helper `arms_cover_null` réutilise la descente `Or` existante pour repérer un `NullLiteral` (l'irréfutable est déjà capté en amont par `is_match_exhaustive`).
**Vérif test.** Ajouter un `compile_fail` : `match (c : Color?) { Color::Red => .., Color::Green => .., Color::Blue => .. }` doit émettre `match_not_exhaustive_enum` mentionnant `null` ; et un `compile_pass` avec l'arm `null => ..` ajouté.
**Ref.** CONV-001 (sema décide la couverture, codegen lit le bloc `unreachable`) ; `mod.rs:93-95` (doc de l'invariant « uncovered → unreachable live ») ; `pattern_lower.rs:80-86` + `147-153` (support `Nullable` côté pattern `null` et épluchage).

---

### [S3] — **mod.rs:240-251** (`collect_bool_literals`) + **mod.rs:171-181** (chemin bool de `is_match_exhaustive`)
**Problème.** L'exhaustivité d'un scrutinee `bool` exige que `true` ET `false` apparaissent en arm non gardé. `collect_bool_literals` ne reconnaît que `HirPattern::BoolLiteral(true|false)` (et la descente `Or`). Or un identifiant qui résout à un `const` booléen est lowerisé en `HirPattern::ConstEq` (`pattern_lower.rs:41-48`, `const_value_ref` accepte `is_bool()` en `pattern_lower.rs:140-142`), **pas** en `BoolLiteral`. Donc :

```axle
const YES : bool = true
const NO  : bool = false
match b { YES => 1, NO => 2 }     // couvre true et false … mais via ConstEq
```

`collect_bool_literals` ne voit ni `true` ni `false` (ce sont des `ConstEq`) → `has_true && has_false` reste `false` → `is_match_exhaustive` renvoie `false` → `missing_enum_variants` renvoie `None` (non-enum) → **diagnostic `match_not_exhaustive` émis à tort** sur un `match` pourtant total.

**Pourquoi.** Faux positif : le compilateur rejette un programme correct. Pas un trou de soundness (il sur-rejette, ne sur-accepte pas), mais une régression d'ergonomie qui contredit le support `ConstEq` introduit ailleurs — `ConstEq` est traité comme une comparaison de premier ordre partout sauf dans l'analyse d'exhaustivité bool, qui l'ignore. Note : prouver l'exhaustivité de `ConstEq` au cas général demande de connaître la **valeur** du const (deux consts pourraient valoir tous deux `true`) ; mais pour `bool` l'ensemble est clos à 2 éléments — on peut évaluer la valeur constante quand elle est connue à la compilation.
**Correction proposée.** Étendre `collect_bool_literals` pour reconnaître un `HirPattern::ConstEq { value }` dont la valeur se const-évalue en un littéral booléen, et positionner `has_true`/`has_false` en conséquence. À défaut (valeur non const-évaluable), ne rien changer — on reste sur le faux positif actuel mais sans régression. Alternative minimale : documenter explicitement la limite (« l'exhaustivité bool n'est prouvée que sur des littéraux `true`/`false`, pas sur des const booléens ») et tracer dans `remaining.md`.
**Ref.** `pattern_lower.rs:109-143` (`const_value_ref` / `ConstEq`) ; `mod.rs:165-183` (`is_match_exhaustive`).

---

### [S3] — **mod.rs:117-121** (branche `None` de `check_exhaustiveness`)
**Problème.** Quand le scrutinee est nullable non-enum (ex. `i32?`) ou tout type pour lequel `missing_enum_variants` renvoie `None`, le diagnostic émis est le **générique** `match_not_exhaustive(&pretty)` — il ne dit pas **quelle** valeur manque. Pour un nullable c'est presque toujours `null` qui manque (ou la borne ouverte). Le message n'oriente pas l'utilisateur vers l'ajout d'un arm `null => ..`.

**Pourquoi.** Qualité de diagnostic, pas soundness. Mais combiné à N1 (qui, une fois corrigé, fera passer les nullable enums par le chemin `Some(missing)`), il serait cohérent que **tous** les nullable produisent un message nommant `null`. Aujourd'hui le nullable non-enum donne un message moins précis que le nullable enum (après fix N1).
**Correction proposée.** Si `matches!(scrutinee_ty, HirType::Nullable(_))` et qu'aucun arm ne couvre `null`, router vers un diagnostic dédié `match_not_exhaustive_nullable` (ou réutiliser `match_not_exhaustive_enum` avec `"null"` comme manquant) qui nomme explicitement le cas `null` manquant. Cohérent avec le fix N1.
**Ref.** `errors/` (catalogue E0xxx) ; `mod.rs:117-121`.

---

### [S4] — **crates/axle_hir/src/pattern.rs:97-103** (`matches_any`) vu depuis **mod.rs:146-149** (`pattern_is_irrefutable`)
**Problème.** `matches_any()` renvoie `true` uniquement pour `Wildcard | Binding(_)`. Un `HirPattern::Struct { fields }` dont **tous les champs listés sont des sous-patterns irréfutables** (ou un `Struct { fields: [] }`, « tous champs implicites = Wildcard », cf. doc `pattern.rs:71-72`) matche en réalité **toute instance de la classe**, mais n'est jamais reconnu irréfutable. Conséquence : `match p { Point { } => .. }` (ou `Point { x: _, y: _ }`) est signalé non-exhaustif et force l'ajout d'un `_` redondant.

**Pourquoi.** Limite de complétude, pas un bug de soundness : le système ne sur-accepte pas, il demande juste un `_` superflu. Et l'exhaustivité de classe n'est **délibérément pas** prouvée (cf. `mod.rs:162-164` : « We deliberately don't try to prove integer / class exhaustiveness »). Donc cohérent avec la dette assumée ; signalé pour traçabilité au cas où l'exhaustivité de classe serait un jour visée.
**Correction proposée.** Aucune action court terme (limite documentée). Si l'exhaustivité de classe mono-type est ajoutée plus tard : un `Struct` est irréfutable ssi tous ses sous-patterns le sont **et** la classe n'a pas de sous-classe habitant le scrutinee (sans RTTI à la couverture, c'est délicat — d'où la dette).
**Ref.** `mod.rs:162-164` (limite assumée) ; `pattern.rs:71-72` (champs manquants = Wildcard implicite).

---

### [S4] — **mod.rs:222-236** (`collect_covered_variants`) — couverture de variante indifférente à la réfutabilité du payload
**Problème.** `collect_covered_variants` compte une variante comme couverte dès qu'un `HirPattern::EnumVariant { variant_index }` apparaît, **sans regarder** ses bindings/payload. Aujourd'hui c'est **sound** parce que le payload d'un variant pattern est purement bindant (l'AST `Variant { bindings: Vec<String> }` ne porte que des noms, jamais de sous-patterns réfutables — cf. `convert_variant_pattern` `pattern_lower.rs:160-234`). Donc `Some(x)` couvre intégralement `Some` : aucun risque de sur-couverture.

**Pourquoi.** Pas un bug actuel — c'est une **invariante de sûreté non locale** : le jour où les variant patterns accepteront des sous-patterns réfutables sur le payload (`Some(0)`, `Some(Inner::A)`), `collect_covered_variants` compterait `Some` comme totalement couvert alors que `Some(1)` resterait non matché → **trou de soundness d'exhaustivité** (sur-acceptation → chute dans `unreachable`). Signalé en prévention.
**Correction proposée.** Documenter dans `collect_covered_variants` que la couverture suppose des payloads non réfutables, et lier cette hypothèse à l'extension future des variant patterns (quand un payload réfutable sera lowerisé, la couverture de la variante devra dépendre de l'irréfutabilité de ses sous-patterns, comme un `Struct`). Tracer dans `remaining.md`.
**Ref.** `pattern_lower.rs:160-234` (payload tag-only / bindant) ; `mod.rs:224-236`.

---

## Doublons

| # | Finding | Déjà couvert par | Angle réfutabilité ajouté ici |
|---|---|---|---|
| D1 | Or-pattern à binding **imbriqué** accepté (`Some(x) \| None`, `Point{x:v} \| ...`) → `x` partiellement initialisé → lecture non initialisée (pointeur garbage = segfault). Le garde `convert_or_pattern` (`pattern_lower.rs:331`) ne teste que `HirPattern::Binding(_)` racine, pas les bindings dans `EnumVariant.bindings` / `Struct.fields`. | **F1** de `SEMA_MATCH_PATTERN_LOWERING_2026-06-29.md` (S2→S1). | Côté **exhaustivité** : un `Some(x) \| None` accepté est correctement compté comme couvrant `Some`+`None` par `collect_covered_variants` (descente `Or`, `mod.rs:229-233`) — donc le bug d'exhaustivité ne **masque pas** le bug de binding, et inversement : les deux coexistent. La descente `Or` de `collect_covered_variants` est saine ; le défaut est uniquement dans `convert_or_pattern`. Aucune nouvelle action — référer à F1. |
| D2 | Identifiant nu d'enum (`Red` sans `::` ni `()`) → `HirPattern::Binding` irréfutable au lieu de variant → catch-all fantôme + arms suivants flagués `unreachable_match_arm`. | **F2** de `SEMA_MATCH_PATTERN_LOWERING_2026-06-29.md` (S2). | Côté **réfutabilité** : `pattern_is_irrefutable` (`mod.rs:146-149`) classe à juste titre ce `Binding` comme irréfutable — la racine du mal est en amont (`convert_pattern` branche `Binding`, `pattern_lower.rs:41-68`, qui n'essaie pas la résolution variant). `is_match_exhaustive` voit alors un arm irréfutable et renvoie `true` → le `match` est « exhaustif » via un binding qui aurait dû être un variant. Donc F2 a aussi un **effet d'exhaustivité faussement positive** (le catch-all rend tout exhaustif). Référer à F2. |
| D3 | Type du `match` figé sur le premier arm (ordre-dépendance, poison `Error`). | **F3** de `SEMA_MATCH_PATTERN_LOWERING_2026-06-29.md`. | Hors lens exhaustivité — pas ré-analysé. |

---

## Synthèse priorisée

1. **N1 (S2, escalade S1 runtime) — `Nullable<Enum>` faussement exhaustif.** `missing_enum_variants` épluche le `Nullable` (`peel_user_id`, `pattern_lower.rs:147-153`) mais `null` n'est jamais une obligation de couverture → un `match` couvrant toutes les variantes mais pas `null` est accepté → au runtime `null` chute dans le bloc `unreachable` de codegen, et le test de tag d'un arm déréférence le pointeur null (segfault). **À corriger en priorité** : réintroduire `null` comme cas manquant quand `scrutinee_ty` est `Nullable` et qu'aucun arm ne couvre `null`. Ajouter `compile_fail`/`compile_pass` (CONV-034). C'est le seul finding **distinct et de soundness** que cette lens apporte au-delà du précédent audit match.
2. **N2 (S3) — const-bool ignorée par l'exhaustivité bool.** `collect_bool_literals` ne compte pas `ConstEq` → faux positif `match_not_exhaustive` sur `match b { YES => .., NO => .. }`. Étendre la descente aux `ConstEq` const-évaluables, ou documenter la limite.
3. **N3 (S3) — diagnostic générique pour nullable non-enum.** Nommer `null` comme cas manquant ; cohérent avec le fix N1.
4. **N4 / N5 (S4) — limites de complétude non bloquantes.** Struct « tous champs implicites » non reconnu irréfutable (dette assumée d'exhaustivité de classe) ; et invariante de sûreté non locale dans `collect_covered_variants` à documenter avant tout payload réfutable de variant. Tracer dans `remaining.md`.
5. **Doublons D1/D2** — le trou or-pattern (binding imbriqué → lecture non initialisée) et le variant nu = catch-all sont déjà documentés (F1/F2). D2 a en plus un effet d'exhaustivité faussement positive (le binding catch-all rend tout `match` total). Pas recomptés — corriger via F1/F2.

**Hygiène production : propre.** Aucun `.unwrap()` / `panic!` / `unreachable!` / `todo!` / `Span::dummy()` / `TypeId::new(0)` hors `#[cfg(test)]` sur le périmètre. Diagnostics via `SemanticError::*` / `error::msg::pattern::*` (CONV-008). Discriminant / `variant_index` stampés et lus par codegen (CONV-001). **Aucune régression du contrat de tests** : les fixes N1 (et N2) ajoutent des `compile_fail`/`compile_pass` à valider explicitement (CONV-034) ; ne pas modifier les samples/invariants existants sans justification.

---

## Statut 2026-07-04

Passe de fix `7cdd0b32` — *"count null in nullable-enum exhaustiveness; compose nullable + is-narrowing"*. Preuves vérifiées par lecture directe.

**N1 (S2, escalade S1 runtime) — `Nullable<Enum>` faussement exhaustif — RÉSOLU.** `missing_enum_variants` réintroduit `null` comme obligation de couverture pour un scrutinee nullable :
- `match_expr/mod.rs:207-213` : `null_covered` accumulé sur chaque arm non gardé via `pattern_covers_null(&arm.pattern)`.
- `mod.rs:225-227` : `if matches!(scrutinee_ty, HirType::Nullable(_)) && !null_covered { missing.push("null".to_string()); }` — un `match` couvrant toutes les variantes mais pas `null` est désormais rapporté non-exhaustif.
- Helper `pattern_covers_null` (`mod.rs:251-257`) : reconnaît `NullLiteral`, descend les `Or`, et retombe sur `matches_any()` pour wildcard/binding irréfutables.
- Samples : `tests/samples/compile_fail/match_nullable_enum_missing_null.axle` (présent) ; companion `tests/samples/pending_features/codegen_incomplete/match_nullable_enum_with_null.axle` (présent — codegen value-enum nullable non implémenté, d'où le classement pending).

**N2 (S3) — const-bool ignorée par l'exhaustivité bool — RÉSIDUEL.** Non fixé par `7cdd0b32`. `collect_bool_literals` (`mod.rs:259+`) ne compte toujours pas un `ConstEq` const-évaluable. Fix bloqué par l'absence d'une table de valeurs de const accessible dans la walk d'exhaustivité (prouver `has_true`/`has_false` exige d'évaluer la valeur constante du pattern). Faux positif conservateur (sur-rejet, pas de trou de soundness). Corps conservé.

**N3 (S3) — diagnostic générique pour nullable non-enum — RÉSIDUEL (qualité).** La branche `None` de `check_exhaustiveness` émet encore le générique `match_not_exhaustive` sans nommer `null` pour un nullable non-enum (`i32?`, …). Non-soundness ; incohérence de qualité avec le chemin enum nullable (qui, post-N1, nomme `null`). Corps conservé.

**N4 / N5 (S4) — limites de complétude latentes/inertes — RÉSIDUEL.** N4 (struct « tous champs implicites » non reconnu irréfutable) et N5 (invariante non locale de `collect_covered_variants` : couverture indifférente à la réfutabilité du payload) restent des dettes documentées, non déclenchables sur l'ensemble actuel de patterns. Corps conservé.

**Verdict :** NEEDS WORK résiduel. 1/5 findings fermés (N1, le seul trou de soundness). N2/N3/N4/N5 conservés. Rapport maintenu.
