# Modèle de données & états illégaux représentables — `axle_hir`

> **Date** : 19 juin 2026
> **Thématique** : choix de modélisation HIR qui forcent du code défensif répété et laissent des états invalides représentables.
> **Sévérité** : prévention de bugs — **structurante** (touche `axle_hir`, donc tous les consommateurs).
> **Risque de régression** : moyen (modifie un type partagé) → migration mécanique guidée par le compilateur (dispatchers exhaustifs = le compilateur liste lui-même les sites à adapter).

---

## Principe

> *Make illegal states unrepresentable.* Chaque état invalide que le type **autorise** est un bug que quelqu'un devra empêcher à la main, dans chaque consommateur, pour toujours. Le bon endroit pour interdire un état n'est pas le `match` du consommateur — c'est le **type**.

Deux cas dans le HIR méritent ce traitement. Tous deux exploitent le fait que les dispatchers codegen sont **exhaustifs** : une fois le type changé, le compilateur **liste lui-même** tous les sites à migrer. La migration est donc sûre.

---

## Cas 1 — `HirIfStmt` : la paire `(else_block, else_if)` encode un état illégal

### Définition actuelle

`crates/axle_hir/src/stmt/payloads.rs` :

```rust
pub struct HirIfStmt {
    pub condition: HirExpr,
    pub then_block: HirBlock,
    pub else_block: Option<HirBlock>,        // else { ... }
    pub else_if: Option<Box<HirStmt>>,       // else if ...
}
```

### Le problème

Le bras `else` d'un `if` est **soit** un bloc (`else { … }`), **soit** un `else if …` chaîné, **soit** rien. C'est une alternative à **trois** cas. Mais le type l'encode comme **deux `Option` indépendants**, ce qui autorise **quatre** combinaisons :

| `else_block` | `else_if` | Sens | Valide ? |
|---|---|---|---|
| `None` | `None` | pas de else | ✅ |
| `Some` | `None` | `else { … }` | ✅ |
| `None` | `Some` | `else if …` | ✅ |
| `Some` | `Some` | **les deux à la fois** | ❌ **illégal** |

L'état `(Some, Some)` n'a **aucun sens** mais est représentable. Aujourd'hui, c'est le *lowering* AST→HIR (`hir_builder/stmt/if_stmt.rs`) qui garantit qu'il ne se produit pas (l'AST distingue déjà les deux formes). Mais cette garantie est **implicite** et **non vérifiée** : rien n'empêche une passe de réécriture (async lowering, monotonic_break, self_tail_call — qui tous reconstruisent des `HirIfStmt`) de produire accidentellement `(Some, Some)`. Et **chaque consommateur** doit gérer la combinaison.

### Coût mesuré

`else_block` / `else_if` sont touchés dans **36 occurrences réparties sur 24 fichiers** de `sema` + `codegen` (mesuré par `grep`). Les formes récurrentes :

```rust
// forme A — test de présence (dans abs_idiom, monotonic_break, if_stmt, codegen/if_stmt…)
if else_block.is_some() || else_if.is_some() { … }

// forme B — match sur le couple (dans async_lowering/segments, double_await, cold_fn…)
match (&i.else_block, &i.else_if) { … }
```

Le cas `(Some, Some)` est soit ignoré (forme A : traité comme « il y a un else », ambigu sur lequel), soit doit être géré explicitement (forme B : 4 bras au lieu de 3). Chacun de ces 24 fichiers est un endroit où une réécriture future peut introduire un bug que **rien ne détecte**.

### Correction proposée

Un enum unique qui rend `(Some, Some)` non représentable :

```rust
// axle_hir/src/stmt/payloads.rs
pub enum HirElse {
    Block(HirBlock),
    ElseIf(Box<HirStmt>),   // toujours un HirStmtKind::If
}

pub struct HirIfStmt {
    pub condition: HirExpr,
    pub then_block: HirBlock,
    pub else_branch: Option<HirElse>,   // None | Block | ElseIf — 3 cas, exactement
}
```

### Migration (guidée par le compilateur)

1. Changer le type dans `axle_hir`.
2. Le `visitor::visit`/`rewrite` casse → adapter `walk_hir_stmt`/`walk_hir_stmt_mut` (un seul `match HirElse`).
3. Chaque `match (&else_block, &else_if)` devient `match &else_branch` à **3 cas** au lieu de 4 — le compilateur signale chaque site.
4. Le lowering `if_stmt.rs` construit `Some(HirElse::Block(..))` / `Some(HirElse::ElseIf(..))` / `None` — l'ambiguïté disparaît à la source.
5. Helper pratique conservé : `HirIfStmt::has_else()` (rapport 02 §4) devient `self.else_branch.is_some()`.

### Bénéfice

- L'état illégal disparaît du type → plus aucune passe ne peut le produire.
- Les 24 fichiers consommateurs passent d'une logique à 4 combinaisons à un `match` à 3 cas **exhaustif** (donc une future variante casserait la compilation).
- Sémantique **identique** : aucun programme `.axle` ne change de comportement.

---

## Cas 2 — `HirExprKind::If` et `HirExprKind::Ternary` : deux variantes, un seul sens

### Définition actuelle

`crates/axle_hir/src/expr/...` :

```rust
pub enum HirExprKind {
    …
    If(HirConditional),       // forme `if c { a } else { b }` en position d'expression
    Ternary(HirConditional),  // forme `c ? a : b`
    …
}

pub struct HirConditional {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
}
```

### Le problème

Les **deux** variantes portent le **même** payload `HirConditional` et ont la **même** sémantique de lowering. Preuve directe dans le dispatcher codegen (`expr/dispatcher.rs`) :

```rust
HirExprKind::Ternary(c) => control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty),
HirExprKind::If(c)      => control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty),
```

… **deux bras, code identique au mot près**. Et dans tous les *autres* consommateurs, on trouve le motif fusionné `HirExprKind::If(c) | HirExprKind::Ternary(c) =>` (**8 sites** : ownership flow walk, double_await, index_signedness, loop_unroll random_access, pretty hir_dump, etc.).

La seule différence entre les deux variantes est **syntaxique** (la forme source d'origine), information qui n'a d'intérêt que pour le LSP (hover/format). Or :
- Soit cette distinction est utilisée → elle devrait être un **champ de discrimination**, pas une variante d'enum dupliquée.
- Soit elle ne l'est pas → la variante `If` est **redondante** et chaque `match` paie une taxe.

### Risque concret

Chaque consommateur de `HirExprKind` doit penser à écrire **les deux** variantes. Un nouveau `match` qui n'en gère qu'une (oubli facile, elles sont rarement côte à côte dans l'esprit) :
- soit ne compile pas (si le `match` est exhaustif sans `_`) — **bon** ;
- soit a un bras `_` qui **avale silencieusement** l'autre variante — **bug muet**.

Le projet a des watchdogs contre les `match …kind` à bras `_` hors dispatchers, ce qui limite le risque, mais ne l'élimine pas pour les `matches!` et les walks partiels.

### Correction proposée

Fusionner en **une** variante, avec discriminant de style optionnel si le LSP en a besoin :

```rust
pub enum HirExprKind {
    …
    Conditional(HirConditional),
    …
}

pub struct HirConditional {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
    pub syntax: CondSyntax,   // Ternary | IfExpr — uniquement pour le pretty/LSP
}

pub enum CondSyntax { Ternary, IfExpr }
```

> **Vérification préalable obligatoire** : confirmer que la distinction `If`/`Ternary` n'est utilisée **que** pour le rendu (pretty/LSP). `grep` montre que tous les sites *sémantiques* (ownership, codegen, analyses) traitent déjà les deux à l'identique → la distinction est purement syntaxique. Si une seule passe sémantique distingue les deux, garder le discriminant `syntax` couvre le cas sans dupliquer la variante.

### Migration

1. Remplacer les deux variantes par `Conditional` + champ `syntax`.
2. Les 8 `If(c) | Ternary(c) =>` deviennent `Conditional(c) =>` (un seul bras).
3. Le dispatcher codegen : un seul bras `Conditional(c) => control::lower_diamond(...)`.
4. Le pretty-printer lit `c.syntax` pour choisir `if`/`?:`.

### Bénéfice

- Un `match HirExprKind` ne peut plus oublier « l'autre » conditionnelle.
- −1 variante, −7 bras dupliqués.
- L'information de syntaxe survit pour le LSP, mais **portée par une donnée**, pas par la structure du type.

---

## Cas 3 (mineur, connexe) — `HashMap<TypeId, ()>` comme ensemble

Déjà listé au rapport 02 §6. C'est aussi un mauvais choix de **type de donnée** : un ensemble d'appartenance modélisé comme une map vers `()`. → `HashSet<TypeId>`. Mentionné ici pour complétude du thème « modèle de données ».

---

## Tableau de synthèse

| Cas | Type | État illégal / redondance | Sites impactés | Correction |
|-----|------|---------------------------|----------------|------------|
| 1 | `HirIfStmt` | `(Some, Some)` représentable | 36 occ / 24 fichiers | `else_branch: Option<HirElse>` |
| 2 | `HirExprKind::{If,Ternary}` | 2 variantes même sémantique | 8 sites `\|` + dispatcher | `Conditional` + `syntax` |
| 3 | `HashMap<TypeId,()>` | map = set déguisé | 3 occ | `HashSet<TypeId>` |

---

## Pourquoi ces deux refontes servent l'objectif « optimiser le HIR avant LLVM »

Les passes d'optimisation HIR (monotonic_break, self_tail_call, async_lowering) **réécrivent** des `if`/conditionnelles. Plus le type est ambigu, plus chaque passe de réécriture doit être prudente et plus elle risque de produire une forme tordue. En rendant les états illégaux non représentables :

- les passes de réécriture deviennent **plus simples à écrire correctement** (moins de cas à couvrir, exhaustivité garantie par le compilateur) ;
- une future optimisation HIR (ex. fusion de branches, hoisting de conditionnelles) part d'un substrat **non ambigu**, donc plus facile à raisonner.

C'est directement la consigne « on doit pouvoir optimiser plus facilement le HIR avant même LLVM ».
