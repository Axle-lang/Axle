# Audit consolidation — `axle_sema::pretty` + `pretty/hir_dump`

**Thématique** : rendu source des types (`pretty_type`) et dump HIR lisible (`--emit=hir`).
**Sévérité dominante** : S3 (divergences d'affichage / perte d'information dans le dump, lacunes de tests). Aucun S1 mémoire, aucun S2 de correction.
**Risque de régression** : très faible. Le périmètre est un outil de développement (`--emit=hir`) et un formateur de diagnostics ; aucun fait n'est consommé par codegen, aucune décision de shape n'y est prise. Toutes les corrections proposées sont iso-sémantiques côté compilation (elles n'affectent que la chaîne de caractères imprimée et la couverture de tests).

Périmètre lu intégralement :
- `crates/axle_sema/src/pretty/mod.rs` (162 l.)
- `crates/axle_sema/src/pretty/hir_dump/mod.rs` (338 l.)
- `crates/axle_sema/src/pretty/hir_dump/expr.rs` (464 l.)
- `crates/axle_sema/src/pretty/hir_dump/stmt.rs` (330 l.)
- `crates/axle_sema/src/pretty/hir_dump/ops.rs` (43 l.)

Vérifications croisées effectuées : alignement `functions`/`lambdas` ↔ ids (`program/mod.rs:293,397` — `push_*` assigne `id = len`, donc index-aligné), payloads `HirCallTarget` (`expr/call_target.rs:25`), `HirExprKind::Lambda(LambdaId)` / `AsyncBlock(Box<HirBlock>)` (`expr/mod.rs:316,291`), `HirConditional` (`expr/payloads.rs:162` — `else_expr` non optionnel), enum `HirType` (`ty/mod.rs:62` — couvert exhaustivement par `pretty_type`), unicité du rendu de type côté LSP (`axle_lsp/src/render.rs:15,75,81` — simple pass-through vers `pretty_type`).

---

## Ce qui est SAIN (à ne pas « corriger »)

Pour éviter une refonte destructrice, voici ce qui est correct et délibéré :

- **`pretty_type` est exhaustif** : chaque variant de `HirType` a un bras, aucun `_` masquant. Un nouveau variant cassera la compilation (conforme à l'esprit CONV-003).
- **`ops.rs` est exhaustif** par famille d'opérateur, doc `//!` explicite l'intention (« un nouveau variant casse ce module »).
- **Source unique de rendu de type** : le LSP (`render.rs`) délègue à `pretty_type`/`pretty_type_id`/`type_name` sans réimplémenter — pas de divergence de spelling entre hover et diagnostics.
- **Pas de `unwrap`/`expect`/`panic` en production** : uniquement `.unwrap_or`, `.unwrap_or_default`, `.unwrap_or_else`, et indexation par `.get(...)` bornée (`expr.rs:36`, `mod.rs:317`). Conforme CONV-021/023.
- **`type_name` fait un scan linéaire assumé et documenté** (`mod.rs:104-110`) : le tableau `types` n'est pas garanti index-aligné, l'indexation directe serait non-sûre. Raisonnement correct.
- **`Nullable(Unit) → "null"`** (`mod.rs:47`) et **`SafeField → "?."`** : cas particuliers intentionnels et corrects.
- **`expr.rs` à 464 lignes est déjà sur l'allowlist organique** de `check_file_lengths.sh` (« un bras de rendu par `HirExprKind` — dispatcher plat, pas de découpe naturelle »). **Ce n'est pas une violation CONV-017.**
- **Alignement id ↔ index** : `write_function`/`write_lambda` étiquettent par index d'énumération, et `call_target_str` résout par `fid.0`/`id.0` ; comme `push_function`/`push_lambda` posent `id = len`, les deux coïncident. **Pas de divergence d'étiquetage.**

---

## Findings

### 1. `HirCallTarget::Lambda` rendu `lambda#{LocalId}` — collision de namespace trompeuse — S3

**Le fait.** Dans `call_target_str` :

```rust
// crates/axle_sema/src/pretty/hir_dump/expr.rs:342
HirCallTarget::Lambda(id) => format!("lambda#{}", id.0),
```

Or `HirCallTarget::Lambda` porte un **`LocalId`** (closure capturée dans un slot local), pas un `LambdaId` :

```rust
// crates/axle_hir/src/expr/call_target.rs:52-53
/// Closure captured as a local. **Codegen rejects.**
Lambda(LocalId),
```

Le dump imprime donc le **numéro de slot local** sous le préfixe `lambda#`, qui se confond visuellement avec :
- l'en-tête de la liste des lambdas, `LambdaId({})` (`mod.rs:211`),
- le rendu d'une valeur lambda `<lambda>` (`expr.rs:246`),
- le rendu d'un local ordinaire `local#{}` (`expr.rs:44`).

Trois orthographes distinctes pour des objets liés, et `lambda#3` peut désigner le local #3, pas la lambda #3.

**Pourquoi c'est un risque.** Lecture d'un dump HIR ambiguë : un mainteneur lisant `lambda#3(...)` croira pointer la `LambdaId(3)` de la section `lambdas:`, alors qu'il s'agit du slot local capturé. C'est un piège de débogage, pas un bug de compilation.

**Correction proposée (iso-sémantique).** Distinguer le namespace local : `format!("local#{}()", id.0)` (l'appel via un local capturé), ou un préfixe explicite `closure-in-local#{}`. Aligne le spelling sur la nature réelle (`LocalId`) et supprime la collision avec `LambdaId`.

---

### 2. `Lambda` / `AsyncBlock` impriment une constante opaque, perdant l'id / la forme — S3

**Le fait.**

```rust
// crates/axle_sema/src/pretty/hir_dump/expr.rs:218
HirExprKind::AsyncBlock(_) => out.push_str("<async-block>"),
// crates/axle_sema/src/pretty/hir_dump/expr.rs:246
HirExprKind::Lambda(_) => out.push_str("<lambda>"),
```

`HirExprKind::Lambda(LambdaId)` (`expr/mod.rs:316`) et `AsyncBlock(Box<HirBlock>)` (`expr/mod.rs:291`) portent de l'information jetée par le dump. À comparer avec les variants voisins qui, eux, exposent leur charge utile à coût constant : `Block(b) => "{ N stmt(s) }"` (`expr.rs:202`), `Match(m) => "match … { N arm(s) }"` (`expr.rs:207`), `CoroCreate` → `coro_create(fn#{})` (`expr.rs:238`).

**Pourquoi c'est un risque.** Le but déclaré du module (`mod.rs:1-7`) est un dump « dix fois plus court que `Debug` mais conservant la forme structurelle ». Imprimer `<lambda>` sans l'id rend impossible de relier un site d'appel à son corps dans la section `lambdas:` ; `<async-block>` masque entièrement la taille du bloc. C'est une lacune de complétude du dump, pas une incorrection.

**Correction proposée (iso-sémantique).**
- `HirExprKind::Lambda(id) => write!(out, "lambda#{}", id.0)` (réutilise l'orthographe de l'en-tête `LambdaId`, et libère le préfixe `lambda#` pour le finding 1).
- `HirExprKind::AsyncBlock(b) => write!(out, "async {{ {} stmt(s) }}", b.stmts.len())` — symétrique du rendu `Block`.

---

### 3. Lacune de tests : `expr.rs`, `stmt.rs`, `ops.rs` n'ont aucun test unitaire — S3

**Le fait.** Recherche `#[test]`/`mod tests` sur les trois fichiers : **zéro**. Les seuls tests du périmètre sont dans `pretty/mod.rs` (4 tests `pretty_type`) et `hir_dump/mod.rs` (3 tests : programme vide, fonction `let`+`return`, `arith`). Le rendu de la **grande majorité** des `HirExprKind` (allocations, casts, `TypeCheck`, refcount, concurrence, `Match`, `NullCoalesce`, lvalues…) et de **tous** les `HirStmtKind` (boucles, try/catch, drops, `ArrayFill`/`ArrayCopy`, `Synchronized`…) n'est jamais exercé. Les tables d'opérateurs `ops.rs` ne sont jamais assertées.

**Pourquoi c'est un risque.** CONV-032/033 exigent happy-path **et** un cas par unité. Une régression silencieuse du spelling (ex. inverser `..`/`..=` dans `write_range`, ou un mauvais séparateur de champ) passerait inaperçue : aucun test ne capture la sortie. Comme `pretty_type` sert aussi les **diagnostics utilisateur** (via le LSP et les checkers tardifs), une dérive du rendu de type dégrade les messages d'erreur sans alarme.

**Correction proposée (iso-sémantique).** Ajouter une table de tests ciblés, sans changer le code :
- `ops.rs` : un test par fonction (`test_arith_op_str_all_variants_*`, etc.) assertant chaque bras — verrouille l'exhaustivité face à un futur variant.
- `expr.rs` : tests `expr_to_str` pour les familles non couvertes — au minimum un par groupe (binaire, alloc, cast/typecheck, refcount, conditionnel, match, lvalue), incluant le cas d'erreur `HirExprKind::Error → "<error>"` et `HirLValue::Error → "<lvalue-error>"`.
- `stmt.rs` : tests `write_stmt` pour `if/else`, `while`, `for`, `try/catch/finally`, et un drop (`DropOwnedObject`), plus le cas `HirStmtKind::Error → "<stmt-error>"`.

Cible : couvrir chaque bras de match au moins une fois, c.-à-d. transformer l'exhaustivité du compilateur en exhaustivité observée.

---

### 4. `pretty_type` couvre les types exotiques mais n'est testé que sur 4 variants — S4

**Le fait.** `pretty_type` (`mod.rs:21-92`) traite correctement et sans `_` tous les variants, y compris les exotiques : `Vec` non signé (`mod.rs:65-84`, mappage `i8→u8` …), `Function`, `Tuple`, `Ptr<T>`, `TypeParam(idx) → "T{idx}"`. Aucun panic possible (pas d'indexation, pas d'`unwrap`). Mais les tests (`mod.rs:121-162`) ne couvrent que `I32`/`Bool`/`Unit`/`Error`, `HeapOwned`, `User` résolu, et `User` non enregistré. Les chemins `Vec` non signé, `Function`, `Tuple`, `Nullable(Unit) → "null"`, `TypeParam` ne sont jamais assertés.

**Pourquoi c'est un risque.** Faible : le code est correct par lecture. Mais le bras `Vec` non signé contient une logique non triviale (mappage scalaire→`u<bits>`) ; une régression y serait invisible. Le cas `Nullable(Unit) → "null"` est un comportement spécial documenté qui mérite un verrou de test (sinon une simplification future le casserait silencieusement).

**Correction proposée (iso-sémantique).** Ajouter `test_pretty_type_vec_unsigned_renders_u_prefix`, `test_pretty_type_nullable_unit_renders_null_literal`, `test_pretty_type_function_signature`, `test_pretty_type_tuple`. Aucun changement de code.

---

### 5. Perte d'information sur `TryResources` et `Destructure` dans le dump — S4

**Le fait.**

```rust
// crates/axle_sema/src/pretty/hir_dump/stmt.rs:55-58
HirStmtKind::TryResources(_) => {
    write_indent(out, indent);
    out.push_str("try-with-resources { … }\n");
}
// crates/axle_sema/src/pretty/hir_dump/stmt.rs:322
HirForPattern::Destructure(_) => "(destructure)".into(),
```

Comme le finding 2, ces bras jettent leur charge utile (corps de la ressource, motif de déstructuration) au lieu d'en imprimer une forme compacte.

**Pourquoi c'est un risque.** Très faible — confort de débogage uniquement. Mais incohérent avec le reste du module qui descend dans les sous-blocs (`Synchronized`, `Block`, `TryCatch` impriment leur corps).

**Correction proposée (iso-sémantique).** Soit imprimer une forme compacte (nombre de ressources / d'éléments de motif), soit assumer explicitement l'élision par un commentaire d'intention. À harmoniser avec les findings 2 ; pas prioritaire.

---

### 6. Récursion non bornée dans `pretty_type` / `write_expr` (latent) — S4

**Le fait.** `pretty_type` (`mod.rs:38,41,48,…`) et `write_expr` (`expr.rs`) récursent sur les types/expressions imbriqués sans garde de profondeur. Une entrée pathologiquement imbriquée (`T*****…` ou une chaîne binaire profonde) provoquerait un débordement de pile.

**Pourquoi c'est un risque.** Latent et faible : (a) `--emit=hir` est un chemin développeur, pas du code embarqué dans le binaire produit ; (b) l'entrée a déjà traversé parser + sema ; (c) tous les walkers HIR du compilateur partagent cette même absence de garde, donc ce n'est pas une singularité de ce module. Je le signale pour exhaustivité, sans le présenter comme actionnable isolément. Le parser n'impose pas de plafond global de profondeur d'expression (vérifié : aucun `MAX_*_DEPTH` côté `axle_parser`), donc la borne amont n'existe pas non plus.

**Correction proposée.** Aucune action locale recommandée (corriger ici sans corriger les autres walkers serait incohérent). Si une garde devait exister, sa place est une limite partagée `axle_common::limits` appliquée en amont, pas une rustine dans le pretty-printer.

---

### 7. `{:?}` sur `BuiltinId` / `ImportId` dans un rendu — S4 (toléré, hors diagnostic)

**Le fait.**

```rust
// crates/axle_sema/src/pretty/hir_dump/expr.rs:335,343
HirCallTarget::Builtin(id) => format!("@builtin#{:?}", id),
HirCallTarget::Import(id) => format!("import#{:?}", id),
```

CONV-009 interdit `{:?}` sur un **type** dans un **diagnostic utilisateur**. Ici il s'agit d'ids (pas de `HirType`) dans le **dump dev** (pas un message d'erreur), donc la règle ne s'applique pas stricto sensu. Le watchdog `check_no_debug_format_in_diag.sh` ne cible que les `_ty`.

**Pourquoi c'est un risque.** Quasi nul. Mention pour traçabilité : ces deux targets sont marquées « **Codegen rejects** » (`call_target.rs:52,54`), donc leur rendu n'est lu qu'en débogage d'un HIR invalide. Acceptable en l'état.

**Correction proposée.** Aucune requise. Si une orthographe stable était souhaitée, exposer un `name()`/`Display` sur `BuiltinId`/`ImportId` côté `axle_hir` ; non prioritaire.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | `Lambda(LocalId)` rendu `lambda#…` : collision de namespace avec `LambdaId` | `expr.rs:342` | S3 | Renommer en `local#…()` / `closure-in-local#…` |
| 2 | `Lambda`/`AsyncBlock` impriment une constante opaque, id/forme perdus | `expr.rs:218,246` | S3 | `lambda#{id}` / `async { N stmt(s) }` |
| 3 | Aucun test unitaire dans `expr.rs`/`stmt.rs`/`ops.rs` | (les 3 fichiers) | S3 | Ajouter tests par bras (happy + cas `Error`) |
| 4 | `pretty_type` : variants exotiques non testés (`Vec` non signé, `Nullable(Unit)`, `Function`, `Tuple`) | `mod.rs:65-90` | S4 | Ajouter 4 tests, code inchangé |
| 5 | `TryResources`/`Destructure` : charge utile jetée dans le dump | `stmt.rs:55,322` | S4 | Forme compacte ou élision assumée |
| 6 | Récursion non bornée (latent, partagé par tous les walkers) | `mod.rs`/`expr.rs` | S4 | Pas d'action locale ; borne amont si besoin |
| 7 | `{:?}` sur ids dans le dump dev (hors diagnostic, toléré) | `expr.rs:335,343` | S4 | Aucune requise |

**Conclusion.** Le module est mémoire-sûr et architecturalement propre : aucun `unwrap`/`panic`, indexation bornée, `pretty_type` exhaustif, source unique de rendu de type partagée avec le LSP, et zéro fait dérivé du shape HIR (le contrat « sema décide, codegen transcrit » n'est pas en cause ici — ce code ne fait que **lire** et formater). Le travail de consolidation utile est : (a) lever les divergences d'affichage des findings 1-2, (b) combler le trou de tests du finding 3 qui verrouillerait toute régression future de spelling — y compris sur le chemin diagnostic via `pretty_type`.
