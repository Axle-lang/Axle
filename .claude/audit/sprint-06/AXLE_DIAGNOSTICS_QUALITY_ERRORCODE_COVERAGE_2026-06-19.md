# Qualité des diagnostics & couverture des codes d'erreur — `sema`

> **Date** : 19 juin 2026
> **Thématique** : richesse des diagnostics (hints, spans), cohérence et complétude du catalogue de codes `Exxxx`.
> **Sévérité** : ergonomie compilateur (UX développeur) — **structurante pour un projet public**.
> **Risque de régression** : nul (ajout de hints/tests ; aucun changement de logique de check).

---

## 1. Le catalogue de codes : volumétrie & trous

**Mesure** (`crates/axle_sema/src/error/code.rs`) :
- **78 codes distincts** définis (99 lignes brutes, certains codes apparaissant plusieurs fois).
- Familles : `E0001–E0031` (typing/flow), `E0280–E0295` (ownership amont), `E0501–E0517` (ownership/borrow), `E0700–E0727` (unsupported/unsafe), `E9999` (interne).

### Trous de numérotation

La numérotation saute : `E0031 → E0280`, `E0282 → E0292`, `E0295 → E0501`, `E0513 → E0517`, `E0517 → E0700`, etc. Ces trous sont **probablement** des réservations de familles (typing = E00xx, ownership = E05xx, …). Ce n'est pas un défaut **si** c'est documenté.

> **Constat** : `.claude/docs/errors/` existe (« Error code catalogue + style guide »). Action : vérifier que ce catalogue documente les **plages réservées** (ex. « E02xx = ownership pré-HIR, E05xx = borrow/move ») et marque les trous comme intentionnels. Sinon, un contributeur ne sait pas s'il peut réutiliser `E0032` ou si c'est interdit.

---

## 2. Pauvreté des hints : 13 `with_hint` pour 78 codes

**Mesure** : seulement **13 sites** appellent `with_hint(...)` dans tout sema (hors tests), pour **78 codes** d'erreur.

### Pourquoi c'est important

Un bon compilateur ne dit pas seulement *quoi* est faux, mais *comment* corriger. Rust a bâti sa réputation là-dessus. Ici, ≈ 83 % des diagnostics n'ont **aucun hint** de correction. Pour un langage à syntaxe TS-like ciblant des développeurs habitués à des messages riches (tsc, rustc), c'est un écart d'ergonomie notable.

### Recommandation (incrémentale, sans feature)

1. **Prioriser les codes les plus fréquemment déclenchés** par les utilisateurs débutants : `E0001` (condition non-bool / type mismatch), `E0707` (raw ptr hors `unsafe`), `E0501–E0508` (borrow/move). Chacun gagne énormément d'un hint « pour corriger : … ».
2. La mécanique existe déjà (`SemanticError::with_hint`) — c'est purement du remplissage de contenu, code par code, sans toucher à la détection.
3. **Garde-fou de cohérence** : un test qui, pour une liste curée de « codes user-facing critiques », vérifie que la factory produit un hint non vide. Ainsi on ne régresse pas et on suit la progression de couverture des hints.

---

## 3. Couverture des codes par les tests `compile_fail`

**Mesure** (corpus `tests/samples/compile_fail`, annotations `// EXPECT_ERROR: Exxxx`) :
- 177 fichiers `compile_fail`, couvrant **54 codes distincts**.
- **24 codes définis n'ont AUCUN test `compile_fail`** :

```
E0007 E0010 E0011 E0012 E0020 E0027 E0028 E0280 E0282 E0292
E0295 E0502 E0503 E0507 E0508 E0509 E0511 E0512 E0702 E0705
E0711 E0725 E0727 E9999
```

### Lecture

- `E9999` (interne) et certains `E07xx` peuvent être testés via tests unitaires inline plutôt que `compile_fail` — à confirmer code par code.
- Mais plusieurs sont des **checks de production réellement atteignables** sans test end-to-end de programme défectueux :
  - `E0511` = `CloseableCheck` (présent dans le registre des checks bloquants !) — aucun `.axle` défectueux ne le déclenche dans le corpus.
  - `E0502 / E0503 / E0507 / E0508 / E0509` = famille **borrow/move** — cœur de la sûreté mémoire, partiellement non couverte en `compile_fail`.
  - `E0705` = nested type (gaté), `E0702`, `E0727` = unsupported/unsafe.

### Pourquoi c'est un risque

Le mandat insiste sur la conservation des « tests où du code axle volontairement défectueux est attendu `result.is_failed` ». Un code d'erreur **sans** fixture défectueuse est un code dont la **régression silencieuse** (le check cesse de déclencher) ne serait détectée par **aucun** test. C'est précisément le genre de bug que le mandat veut prévenir : un assouplissement involontaire d'un check borrow/move qui laisserait passer du code unsafe.

### Recommandation

Pour chaque code de la liste **réellement atteignable** par du code source (en excluant `E9999` et les internes), ajouter **un** fixture `compile_fail` minimal avec `// EXPECT_ERROR: Exxxx`. Priorité absolue à la famille borrow/move (`E0502/E0503/E0507/E0508/E0509`) et à `E0511`, car ce sont des garde-fous mémoire. C'est ≈ 15–20 petits fichiers `.axle`, à coût faible et à valeur de non-régression élevée.

---

## 4. Cohérence de style des messages

**Mesure** : 154 usages de la macro `def_error!`, messages centralisés dans `error/msg/*` (par famille : `access`, `arith`, `ownership`, `flow`, …). C'est **bien** : surface centralisée, watchdogs `check_no_format_in_diag.sh` / `check_no_debug_format_in_diag.sh` actifs.

### Recommandation légère

Vérifier l'uniformité de **forme** des 154 messages (le `.claude/docs/errors/` mentionne un « style guide ») :
- temps/voix homogènes (« cannot X » vs « X is not allowed » vs « X rejected ») ;
- présence systématique du **sujet** (quel identifiant / quel type) sans tomber dans le `{:?}` interdit ;
- terminaison cohérente (pas de mélange ponctuation finale).

Un petit script informationnel (comme `track_hardcoded_strings.sh`) pourrait lister les messages qui dévient du patron, sans gate CI.

---

## 5. Synthèse

| # | Constat | Mesure | Action | Priorité |
|---|---------|--------|--------|----------|
| 1 | Trous de numérotation | E0031→E0280, … | documenter les plages réservées | basse |
| 2 | Hints quasi absents | 13 / 78 codes | remplir les hints des codes user-critiques | moyenne |
| 3 | Codes sans `compile_fail` | **24** dont borrow/move | ajouter fixtures défectueux ciblés | **haute** |
| 4 | Style des messages | 154 messages | audit d'uniformité (style guide) | basse |

**Cœur du rapport** : le point 3. Les codes de sûreté mémoire (`E05xx`) **doivent** tous avoir un test de programme défectueux attendu en échec, sinon leur régression passerait inaperçue — ce qui contredit directement la consigne « aucune merde mémoire ».
