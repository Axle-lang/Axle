# NAMING_CLEANUP_AUDIT — Axle compiler

> **Périmètre** : naming des modules, fichiers, fonctions, constantes ; cleanup du code mort, doc-comments manquants, conventions à harmoniser.

---

## 1. Statut global

`MAINTENANCE`. Le gros body original (451 lignes) a été retiré : la quasi-totalité des items soit avait déjà landé (cf. git log), soit ses citations étaient stales (fichiers renommés/déplacés depuis), soit ses counts étaient obsolètes (TODO/FIXME 85→1, pub→pub(crate) 80→7 restants sur 187, …).

La convention `lower_*` / `emit_*` est documentée dans `crates/axle_codegen/src/hir_codegen/mod.rs` (top doc, round 7).

---

## 2. OPEN ITEMS

### 2.1 Convention naming — dispatched stmt handlers no-prefix (S4)

Cinq handlers du dispatcher `stmt/dispatcher.rs` portent encore un nom sans le préfixe `lower_<HirStmtKind>` requis par la convention :

- `while_stmt` (`hir_codegen/loops/`)
- `do_while`
- `for_loop`
- `array_fill` / `array_copy`
- `super_call`

Refactor mécanique mais plus large que le batch landé en round 8 (les `loops/` ont beaucoup de callers internes). Sprint dédié.

### 2.2 E.5 final 7 `pub fn` dans `hir_builder` (S4)

96% du surface est déjà `pub(crate)`. Reste 7 sites `pub fn` à tighten une fois un caller-audit confirme l'absence de consommateurs externes. Low priority.

### 2.3 Doc-comments cross-crate (S3)

Audit fin (ligne-à-ligne) requis ; les counts originaux (~80 manquants) sont stales mais le gap reste — spot-check sur `axle_common::abi` montre ~3 sites pub sans `///`. Sprint séparé.
