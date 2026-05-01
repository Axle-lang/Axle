# Axle — Audit Sema (résiduel après nettoyage)

> Périmètre originel : bug i64 + lacunes sema. Les sections i64 (§1.1, §1.2, §1.3) et plusieurs lacunes sema (§2.1 mutability, §2.3 unreachable code) sont **landed**. Ce qui reste ci-dessous.

---

## §2.2 — Division par zéro littérale non détectée

**Fichier** : `crates/axle_sema/src/hir_builder/expr/arith_binary.rs`

```axle
let x : i32 = 5 / 0;   // ← compile, crash à l'exécution (SIGFPE)
let y : i32 = 7 % 0;   // ← idem
```

**Fix** : après la résolution des opérandes, si l'op est `Div`/`Mod` et que le RHS est `IntLiteral(0)` ou `FloatLiteral(0.0)`, émettre `SemanticError` (E0001 ou nouveau E02xx) avec span du RHS.

---

## §2.5 — Overflow silencieux sur arithmétique littérale

**Fichier** : `crates/axle_sema/src/hir_builder/expr/arith_binary.rs`

```axle
let x : i8 = 100 + 100;   // 200 ne tient pas dans i8 → compile, overflow
let y : i32 = 2_000_000_000 * 2;  // overflow i32 silencieux
```

Les littéraux individuels sont range-checked, mais la valeur calculée à la combinaison ne l'est pas.

**Fix** : quand les deux opérandes sont `IntLiteral`, évaluer le résultat (avec `checked_add` / `checked_mul` / etc.) et le valider contre le `result_ty` cible si une largeur entière bornée est connue. Réutiliser le pattern `int_literal_out_of_range`.

---

## §2.6 — Paramètre dupliqué : compilation continue avec un état corrompu

**Fichier** : `crates/axle_sema/src/hir_builder/function.rs:46-67`

L'erreur `duplicate_parameter` est émise (ligne 46-49), puis `ctx.scope.declare` est appelé quand même (ligne 60-67). Conséquences : le second paramètre écrase le premier dans le scope, les références au nom dans le corps résolvent vers un `ParamId` différent de celui qu'attend codegen → `internal_err`.

**Fix** : après `ctx.err(...)`, ne pas déclarer le paramètre dupliqué dans le scope (le premier reste visible). Toujours allouer un `ParamId` (pour ne pas casser l'indexation ABI), mais skipper le `declare`.

---

## §2.7 — `bool_condition` ne couvre pas `for-of` et `switch`

**Fichier** : `crates/axle_sema/src/hir_builder/flow/bool_condition.rs:30-44`

Le checker visite `If` / `While` / `DoWhile` / `ForLoop` mais ignore `ForOf` et `Switch`. Conséquences :

- Une condition non-bool dans le corps d'un `for-of` n'est pas détectée tant qu'on n'y descend pas.
- Switch ne vérifie rien.

**Fix** : ajouter les arms `HirStmtKind::ForOf` (descendre dans le body uniquement — l'iterable n'est pas une condition bool) et `HirStmtKind::Switch` (walker chaque case body).

---

## Ordre d'implémentation suggéré

1. §2.6 — dup-param (~20 min)
2. §2.2 — div-by-zero (~30 min)
3. §2.7 — bool_condition ForOf+Switch (~30 min)
4. §2.5 — literal arithmetic overflow (~1 h)

Tests : ajouter un sample par item dans `tests/samples/compile_fail/` ou un cas dans `axle_sema/src/tests/core/error_cases.rs`.
