# PREPARED — Intégrité de portée / nettoyage mémoire (HIR)

> **✅ IMPLÉMENTÉ (vérifié 2026-06-19).** L'« Option Y » décrite ici est landée :
> `rewrite_value_blocks` + `rewrite_value_blocks_in_stmt`
> (`axle_hir/src/visitor/rewrite.rs`, réexportés `visitor/mod.rs`), appelés par
> `drop_insertion/mod.rs` (`rewrite_block`) et `refcount_balance.rs`
> (`impl HirStmtRewrite`). Tests `test_value_block_owning_binding_gets_one_dec` +
> `count_decs_deep`. Ce document reste comme trace du design ; ne rien ré-appliquer.


> **But.** Pré-mâcher la tâche de l'audit `integrite-portee-…-hir.md` pour qu'au
> reset du quota l'implémentation prenne ~quelques minutes (hors run/tests).
> Code ancré sur les **vrais types/chemins** vérifiés fichier par fichier
> (2026-06-15).
>
> **Révision 2** — la révision 1 (passe `value_block_flatten` par splice) était
> **fausse** : elle visait `let n = { … }`, une syntaxe que le parser ne produit
> pas. Vérité établie ci-dessous + design corrigé (« Option Y : descente dans les
> blocs en position valeur »). Lire §0 et §1 avant tout.
>
> **Ne créer aucun fichier source maintenant** (agents parallèles). Tout est en
> bloc ici ; appliquer au reset.

---

## 0. TL;DR — état réel vs audit (VÉRIFIÉ)

| Thème | Verdict réel | Action |
|---|---|---|
| **A1 — UAF tail-return `Shared`** (`fn f():Shared{ let c=…; c }`) | **DÉJÀ CORRIGÉ.** `finalize_block_tail`→`hoist_result_past_decs` (`walker_ops.rs:174`) skippe les locals aliasés (`collect_exit_escaping_locals`). Test `test_block_yielding_owned_local_emits_no_dec` (`drop_insertion/mod.rs:466`) le verrouille (assert 0 dec). | **Aucune.** Ne pas re-corriger. |
| **A2 — fuite/double-free sur bloc en POSITION VALEUR** | **CONFIRMÉ, mais la surface réelle ≠ celle de l'audit.** Le **seul** bloc-valeur que le langage produit est un **corps d'arm de `match`** (`patterns.rs:204-208` — unique site qui crée `ExpressionKind::Block`). `let n = { … }` **ne parse pas**. Les deux passes mutantes (`refcount_balance`, `drop_insertion`) roulent sur `HirStmtRewrite::walk_stmt_rewrite` qui **ne descend pas dans les expressions** → un binding possédant dans un corps d'arm n'est ni inc'd ni dec'd → **fuite** (et **double-free** sur alias interne). Codegen innocent : `match_expr.rs:81` `cg.lower_expr(&arm.body)` n'émet aucun nettoyage. | **C'est LA tâche.** Option Y (§2-3). |
| A.6 / B / C / D | inchangés (hors P0). | §6. |

**Le seul fix mémoire = A2, surface = corps d'arm de `match`.** A1 est un faux
positif (déjà réglé) ; l'unification `flush_scope_for_value_exit` de l'audit §3.3
est cosmétique et risquée → **on ne la fait pas**.

> ⚠️ Pas de LLVM en prépa : le **test unitaire Rust** (§5.1, sur HIR construit à
> la main, sans codegen) est le garde-fou déterministe. Les `.axle` (§5.2) sont
> end-to-end (double-free → SIGSEGV observable).

---

## 1. Faits vérifiés (la base du design)

### 1.1 Origine UNIQUE d'un bloc en position valeur
- `crates/axle_parser/src/patterns.rs:204-208` : un corps d'arm `=> { … }` →
  `ExpressionKind::Block(block)`. **Seul** site produisant un block-expression
  (grep exhaustif : 1 hit). Les branches de ternaire viennent de
  `parse_expression` → **jamais** un bloc.
- `hir_builder/expr/mod.rs:87` : `ExpressionKind::Block(b) => control::block_expr`
  → `HirExprKind::Block(Box<HirBlock>)` (`ctrl/mod.rs:20-31`).
- `hir_builder/expr/mod.rs:89-93` : `ExpressionKind::Ternary{…}` →
  `HirExprKind::Ternary(HirConditional)`. **`HirExprKind::If` n'est produit nulle
  part** par le builder (vestigial) → à ignorer.
- `match_expr` (`ctrl/match_expr.rs`) → `HirExprKind::Match(HirMatch{ scrutinee,
  arms })`, `HirMatchArm{ pattern, guard, body: HirExpr, span }`. Quand l'arm est
  `=> { … }`, `arm.body.kind == HirExprKind::Block(HirBlock{ stmts, result, span })`.

### 1.2 Pourquoi ça fuit (le mécanisme)
- `refcount_balance` (`refcount_balance.rs:174`) + `drop_insertion`
  (`drop_insertion/mod.rs:364`) implémentent `HirStmtRewrite`.
- `walk_stmt_rewrite` (`crates/axle_hir/src/visitor/rewrite.rs:61-138`) descend
  uniquement dans les blocs **portés par un statement** (If/While/DoWhile/ForLoop/
  ForOf/Block-stmt/TryCatch/Synchronized) et ré-émet `VariableDecl`/`Expression`/
  `Return`/`Throw`/… **verbatim, sans toucher leurs expressions** (l.115-135).
- Donc un `HirExprKind::Match` (et ses arm-body `Block`) atteint via
  `Return(match …)`, `let r = match …`, `Expression(match …)` est **invisible**.
- Codegen low!e l'arm body via `cg.lower_expr(&arm.body)` (`match_expr.rs:81`)
  sans nettoyage : il évalue le bloc et `store` la valeur. Donc le cleanup doit
  être **stampé dans l'arm-body block par sema** — ce qui n'arrive jamais.

### 1.3 Ce qui marche déjà et qu'on RÉUTILISE
- `drop_insertion::Walker::rewrite_block` (`mod.rs:370`) **sait déjà** nettoyer un
  `HirBlock` avec bindings possédants + tail result : push scope, `handle_stmt`
  par stmt, `finalize_block_tail` → `hoist_result_past_decs` (skip de l'alias du
  result). **Un corps d'arm EST un `HirBlock` structurellement identique** à un
  corps de fonction → si on l'atteint et appelle `rewrite_block` dessus, il
  devient auto-nettoyant, sans aucune nouvelle logique de cleanup.
- `refcount_balance::Walker::rewrite_block` (défaut = `walk_block_rewrite`) émet
  les `RefcountInc` des alias `let q = p` rencontrés. Idem : appeler
  `rewrite_block` sur l'arm body suffit.

### 1.4 Outils confirmés
- `axle_hir::visitor::{HirStmtRewrite, walk_stmt_rewrite, walk_block_rewrite}`
  (re-exportés ; usage : `axle_hir::visitor::walk_stmt_rewrite`).
- `walk_hir_expr_mut` (`visitor/visit_mut.rs:194`) = squelette de descente
  expression exhaustif (référence pour énumérer les arms).
- Types : `HirConditional{cond,then_expr,else_expr}`, `HirMatch{scrutinee,arms}`,
  `HirMatchArm{…, body: HirExpr}`, `HirBlock{stmts, result: Option<Box<HirExpr>>}`.

---

## 2. Design corrigé — « Option Y : descendre dans les blocs en position valeur »

**Principe.** Ne PAS aplatir (impossible : les arms sont conditionnels). À la
place : faire **descendre `refcount_balance` et `drop_insertion` dans les blocs en
position valeur** (corps d'arm de `match`, et tout `Block`/`AsyncBlock`/branche
conditionnelle), et appeler leur **`rewrite_block` existant** sur chacun. Le bloc
est nettoyé **en place** (les decs/incs restent dans le bloc) → exécutés
conditionnellement avec lui → toujours équilibrés (alloc+dec dans la même branche).

**Pourquoi c'est correct ET supérieur à l'aplatissement :**
- Pas de hissage → aucun problème d'ordre d'évaluation, aucune exécution
  inconditionnelle d'une branche conditionnelle. On peut donc descendre dans
  **toutes** les positions (eager ET court-circuit/conditionnelles) sans danger :
  `match`, `&&`/`||`, `??`, ternaire, arguments d'appel, blocs imbriqués.
- Réutilise la machinerie A1 déjà prouvée (`rewrite_block` + `hoist_result_past_decs`).
- Aucune réécriture de structure de contrôle, aucun temp, aucune interaction
  fragile avec le chemin reassignment de `refcount_balance`.

**Seam unique partagé** : une fonction `rewrite_value_blocks(v, expr)` dans
`axle_hir::visitor::rewrite`, générique sur `HirStmtRewrite`, qui descend
l'expression comme `walk_hir_expr_mut` mais appelle `v.rewrite_block(b)` sur chaque
`Block`/`AsyncBlock`. Les deux passes l'appellent sur les expressions de chaque
statement (et sur `block.result`).

### Invariant de scope (drop_insertion)
`rewrite_block` push/pop **son propre** frame de scope → appeler `rewrite_block`
sur un arm body au milieu du traitement du statement enclosant est **équilibré** :
l'arm body obtient un scope frais, ses bindings y sont enregistrés et dec'd à la
fin du bloc (dans le bloc), jamais dans le scope enclosant. Pas de double-free.

---

## 3. CODE — Option Y

### 3.1 NOUVEAU — `axle_hir/src/visitor/rewrite.rs` : ajouter `rewrite_value_blocks`

Ajouter (après `walk_stmt_rewrite`, l.138) la fonction + l'import expr en tête de
fichier (`use crate::expr::{HirExpr, HirExprKind};`). Exhaustive sur `HirExprKind`
(même discipline que `walk_hir_expr_mut` ; un nouveau variant force une décision).

```rust
use crate::expr::{HirExpr, HirExprKind};

/// Descend the value-carrying positions of `expr` and invoke
/// [`HirStmtRewrite::rewrite_block`] on every **value-position block** — a
/// `match` arm body `{ … }`, a `Block` / `AsyncBlock` expression, a conditional
/// branch. The statement-list rewriters use this to reach blocks living in
/// expression position: [`walk_stmt_rewrite`] descends only into
/// statement-position blocks, so an owning binding declared inside a `match`
/// arm body would otherwise never get its scope-exit cleanup.
///
/// Cleanup is inserted **in place** inside each block (never hoisted), so
/// descending into a conditionally-evaluated position (a `match` arm, a `&&`
/// right operand) is sound: the inserted decs / incs run on exactly the paths
/// their bindings are allocated on. Mirrors the descent shape of
/// `super::visit_mut::walk_hir_expr_mut`; a new `HirExprKind` breaks the build
/// until its routing is decided here.
pub fn rewrite_value_blocks<V: HirStmtRewrite + ?Sized>(v: &mut V, expr: &mut HirExpr) {
    match &mut expr.kind {
        // The value-position blocks: hand each to the pass's block rewriter.
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => v.rewrite_block(b),

        HirExprKind::Match(m) => {
            rewrite_value_blocks(v, &mut m.scrutinee);
            for arm in m.arms.iter_mut() {
                if let Some(g) = arm.guard.as_mut() {
                    rewrite_value_blocks(v, g);
                }
                rewrite_value_blocks(v, &mut arm.body);
            }
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            rewrite_value_blocks(v, &mut c.cond);
            rewrite_value_blocks(v, &mut c.then_expr);
            rewrite_value_blocks(v, &mut c.else_expr);
        }
        HirExprKind::NullCoalesce(nc) => {
            rewrite_value_blocks(v, &mut nc.lhs);
            rewrite_value_blocks(v, &mut nc.rhs);
        }

        // Descend every sub-expression (a value-block can hide anywhere).
        HirExprKind::Call(c) => {
            for a in c.args.iter_mut() {
                rewrite_value_blocks(v, a);
            }
        }
        HirExprKind::EnumCtor { payload, .. } => {
            for a in payload.iter_mut() {
                rewrite_value_blocks(v, a);
            }
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts.iter_mut() {
                rewrite_value_blocks(v, p);
            }
        }
        HirExprKind::ArithBinary(b) => {
            rewrite_value_blocks(v, &mut b.lhs);
            rewrite_value_blocks(v, &mut b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            rewrite_value_blocks(v, &mut b.lhs);
            rewrite_value_blocks(v, &mut b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            rewrite_value_blocks(v, &mut b.lhs);
            rewrite_value_blocks(v, &mut b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            rewrite_value_blocks(v, &mut b.lhs);
            rewrite_value_blocks(v, &mut b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            rewrite_value_blocks(v, &mut r.lo);
            rewrite_value_blocks(v, &mut r.hi);
        }
        HirExprKind::Unary(u) => rewrite_value_blocks(v, &mut u.operand),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
            rewrite_value_blocks(v, &mut f.receiver)
        }
        HirExprKind::TupleAccess { base, .. } => rewrite_value_blocks(v, base),
        HirExprKind::Index(i) => {
            rewrite_value_blocks(v, &mut i.receiver);
            rewrite_value_blocks(v, &mut i.idx);
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for a in a.args.iter_mut() {
                rewrite_value_blocks(v, a);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for a in a.args.iter_mut() {
                rewrite_value_blocks(v, a);
            }
        }
        HirExprKind::MallocArray(m) => rewrite_value_blocks(v, &mut m.count),
        HirExprKind::StructInit(s) => {
            for f in s.fields.iter_mut() {
                rewrite_value_blocks(v, &mut f.value);
            }
        }
        HirExprKind::ArrayInit(es) | HirExprKind::TupleInit(es) => {
            for e in es.iter_mut() {
                rewrite_value_blocks(v, e);
            }
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            rewrite_value_blocks(v, value);
            rewrite_value_blocks(v, count);
        }
        HirExprKind::Assign(a) => rewrite_value_blocks(v, &mut a.value),
        HirExprKind::Compound(c) => rewrite_value_blocks(v, &mut c.value),
        HirExprKind::Cast(c) => rewrite_value_blocks(v, &mut c.expr),
        HirExprKind::TypeCheck(t) => rewrite_value_blocks(v, &mut t.expr),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::TryUnwrapShared(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner)
        | HirExprKind::Spawn(inner)
        | HirExprKind::TaskIsAlive(inner)
        | HirExprKind::FutureIsDone(inner) => rewrite_value_blocks(v, inner),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            rewrite_value_blocks(v, inner)
        }
        HirExprKind::Await(a) => rewrite_value_blocks(v, &mut a.future),
        HirExprKind::AwaitTimeout(a) => {
            rewrite_value_blocks(v, &mut a.future);
            rewrite_value_blocks(v, &mut a.millis);
        }
        HirExprKind::CoroCreate(c) => {
            for a in c.args.iter_mut() {
                rewrite_value_blocks(v, a);
            }
        }

        // Leaves — no nested expression to descend.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::This
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::IncDec(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
    }
}

/// Reach the value-position blocks hosted by `stmt`'s **own** expressions
/// (condition, init, returned / thrown value). Statement-position blocks
/// (`if`/loop/`try` bodies) are NOT touched here — `walk_stmt_rewrite` already
/// descends into those. Lets a `HirStmtRewrite` pass clean a `match` arm body
/// reached through `let r = match …` / `return match …` / `match …;`.
pub fn rewrite_value_blocks_in_stmt<V: HirStmtRewrite + ?Sized>(v: &mut V, stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(d) => {
            if let Some(init) = d.init.as_mut() {
                rewrite_value_blocks(v, init);
            }
        }
        HirStmtKind::Expression(e) => rewrite_value_blocks(v, e),
        HirStmtKind::Return(Some(e)) => rewrite_value_blocks(v, e),
        HirStmtKind::Throw(t) => rewrite_value_blocks(v, &mut t.value),
        HirStmtKind::Free(e) => rewrite_value_blocks(v, e),
        HirStmtKind::If(i) => rewrite_value_blocks(v, &mut i.condition),
        HirStmtKind::While(w) => rewrite_value_blocks(v, &mut w.condition),
        HirStmtKind::DoWhile(d) => rewrite_value_blocks(v, &mut d.condition),
        // ForLoop / ForOf carry an init/iterable expr that could host a value
        // block; add when needed. Other kinds host no value-position block in
        // their own (non-body) expressions.
        _ => {}
    }
}
```

> Et exporter les deux fns dans `axle_hir/src/visitor/mod.rs` à côté de
> `walk_stmt_rewrite` (vérifier la ligne `pub use rewrite::{…}`).
> `HirStmt`/`HirStmtKind` sont déjà importés dans `rewrite.rs` (l.26).

### 3.2 EDIT — `drop_insertion/mod.rs` : descendre dans les blocs-valeur

Remplacer `rewrite_block` (mod.rs:370-381) par :

```rust
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        self.scopes.push(Vec::new());

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = std::mem::take(&mut block.stmts);
        for mut stmt in stmts {
            // Reach value-position blocks (a `match` arm body, a block expr)
            // that `walk_stmt_rewrite` skips, so their owning bindings get
            // scope-exit cleanup. Each inner block is rewritten with its own
            // pushed scope frame (balanced), so this never disturbs the
            // enclosing scope stack.
            axle_hir::visitor::rewrite_value_blocks_in_stmt(self, &mut stmt);
            self.rewrite_stmt(stmt, &mut rewritten);
        }
        // The tail result may itself host a value-position block
        // (`fn f() { … match k { … } }`); clean those arm bodies too. The
        // enclosing-binding hoist for the result is handled by
        // `finalize_block_tail` below.
        if let Some(result) = block.result.as_mut() {
            axle_hir::visitor::rewrite_value_blocks(self, result);
        }

        self.finalize_block_tail(block, &mut rewritten);
        block.stmts = rewritten;
    }
```

> `rewrite_stmt` → `handle_stmt` reste inchangé. `handle_stmt` consomme déjà le
> statement après que ses arm-bodies ont été nettoyés (descente faite avant).
> `walk_stmt_rewrite` (appelé dans handle_stmt pour If/Block-stmt/…) continue de
> gérer les blocs **statement** ; aucun double traitement (les arm-bodies sont en
> position expression, pas statement).

### 3.3 EDIT — `refcount_balance.rs` : descendre dans les blocs-valeur

Le `Walker` utilise le `rewrite_block` par défaut (`walk_block_rewrite`, qui
ignore `block.result`). Override `rewrite_block` + descendre par statement.
Remplacer l'`impl HirStmtRewrite for Walker<'_>` (l.174-214) :

```rust
impl HirStmtRewrite for Walker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block); // existing per-statement rewrite
        // walk_block_rewrite leaves block.result untouched; a tail `match`
        // there still needs its arm-body aliases balanced.
        if let Some(result) = block.result.as_mut() {
            rewrite_value_blocks(self, result);
        }
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // (… inc/dec emission on &stmt.kind, unchanged …)
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            // … existing alias-inc logic …
        } else if let HirStmtKind::Expression(e) = &stmt.kind {
            // … existing reassignment inc+dec logic …
        }
        // Reach value-position blocks (match arm bodies) in this statement's
        // own expressions before re-emitting it.
        rewrite_value_blocks_in_stmt(self, &mut stmt);
        walk_stmt_rewrite(self, stmt, out);
    }
}
```

> Ajouter aux imports (`refcount_balance.rs:40-44`) :
> `use axle_hir::visitor::{walk_block_rewrite, rewrite_value_blocks, rewrite_value_blocks_in_stmt};`
> (à côté de `walk_stmt_rewrite, HirStmtRewrite` déjà importés). Et `HirBlock`
> dans la liste `axle_hir::{…}` (déjà importé pour les tests ; sinon l'ajouter).

### 3.4 PAS de nouveau fichier de passe, PAS de modif d'orchestrate
Option Y vit **dans les deux passes existantes** + un helper visitor. Aucun
changement de pipeline/registry. (La rév. 1 ajoutait une passe — abandonné.)

---

## 4. Pourquoi c'est correct (cas confirmé)

```ts
fn pick(k: i32) : i32 {
    return match k {
        0 => { let s = new shared Cell(1); s.n },
        _ => 99,
    };
}
```
HIR : `Return(Match{ arms: [ arm0.body = Block{ stmts:[let s=SharedAlloc], result: s.n }, … ] })`.

Avant : `drop_insertion` ré-émet `Return(match …)` verbatim → arm0.body jamais
visité → `s` jamais dec'd → **fuite**.

Après (Option Y) : `rewrite_block` du corps de `pick` → pour le `Return`,
`rewrite_value_blocks_in_stmt` descend dans `Match` → arm0.body est un `Block` →
`self.rewrite_block(arm0_block)` :
- push scope `[s]`, `let s` enregistré ;
- `finalize_block_tail` : result `s.n` lit `s` → `hoist_result_past_decs` → `tmp =
  s.n` (copie POD, `s` non aliasé) → `dec s` → result = `tmp`.

→ `s` dec'd exactement une fois, **dans** l'arm body, exécuté seulement si l'arm
0 est pris. Codegen `block_expr` lowering exécute les decs puis le result.
**Fuite corrigée.** Idem alias interne `let q = p` dans un arm → `refcount_balance`
le voit (via le même chemin) → `inc` → **double-free corrigé**.

---

## 5. TESTS

### 5.1 Test unitaire Rust (PRIMAIRE, sans LLVM)

Au niveau HIR on peut construire un `Block` en position valeur **directement**
(le test n'a pas à passer par le parser). À ajouter dans
`drop_insertion/mod.rs` `mod tests` (réutilise les helpers `sp()`, `shared_ty()`,
`count_refcount_decs` déjà présents) :

```rust
    /// A value-position Block declaring an owning Shared binding (the shape a
    /// `match` arm body `=> { let s = …; s.n }` lowers to) must have its inner
    /// `s` decremented exactly once — Option Y descends into the block.
    #[test]
    fn test_value_block_owning_binding_gets_one_dec() {
        use axle_hir::{HirFieldExpr, HirStmt, HirStmtKind};
        let s = LocalId::new(0);
        let n = LocalId::new(1);
        let inner_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: s, name: "s".into(), ty: shared_ty(),
                init: Some(/* SharedAlloc, cf. function_yielding_owned_local */
                    HirExpr::new(HirNodeId::new(0), sp(), shared_ty(),
                        HirExprKind::SharedAlloc(HirAllocation {
                            ty: TypeId::new(1), args: vec![],
                            strategy: HirAllocStrategy::default() }))),
                mutability: Mutability::Mutable,
            }), sp());
        let field = HirExpr::new(HirNodeId::new(0), sp(), HirType::I32,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(HirExpr::new(HirNodeId::new(0), sp(), shared_ty(),
                    HirExprKind::Local(s))),
                index: 0, origin: TypeId::new(1), load_attrs: Default::default() }));
        let value_block = HirExpr::new(HirNodeId::new(0), sp(), HirType::I32,
            HirExprKind::Block(Box::new(HirBlock::with_result(vec![inner_decl], field, sp()))));
        // `let n = <value-block>;` — at HIR level, init carries the Block.
        let n_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: n, name: "n".into(), ty: HirType::I32,
                init: Some(value_block), mutability: Mutability::Mutable }), sp());

        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(), return_type: HirType::I32,
            body: HirBlock::new(vec![n_decl], sp()),
            locals: vec![
                HirLocal { id: s, name: "s".into(), ty: shared_ty(), span: sp(), ..Default::default() },
                HirLocal { id: n, name: "n".into(), ty: HirType::I32, span: sp(), ..Default::default() },
            ],
            span: sp(), ..Default::default()
        });
        let mut errors = Vec::new();
        run(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected: {errors:?}");
        // Before Option Y this is 0 (block never visited); after, exactly 1.
        let body = &prog.functions[0].body;
        let count = count_decs_recursive(body); // see helper below
        assert_eq!(count, 1, "the owning binding inside the value-block must be dec'd once");
    }
```

> `count_refcount_decs` existant ne compte que le niveau top du bloc → le dec est
> **dans** l'arm/value-block. Ajouter un helper récursif :
> ```rust
> fn count_decs_recursive(block: &HirBlock) -> usize {
>     fn in_expr(e: &HirExpr) -> usize {
>         match &e.kind {
>             HirExprKind::RefcountDec { .. } => 1,
>             HirExprKind::Block(b) => count_decs_recursive(b),
>             _ => 0, // suffit pour ce test (le dec est dans un Block result/stmt)
>         }
>     }
>     block.stmts.iter().map(|s| match &s.kind {
>         HirStmtKind::Expression(e) => in_expr(e),
>         HirStmtKind::VariableDecl(d) => d.init.as_ref().map_or(0, in_expr),
>         _ => 0,
>     }).sum::<usize>()
>      + block.result.as_ref().map_or(0, |r| in_expr(r))
> }
> ```
> ⚠️ Ce helper est minimal ; l'affiner si le dec atterrit ailleurs après le hoist
> (il devient un `Expression(RefcountDec)` **statement** dans l'arm-body block →
> compté par la branche `Expression`). Le valider en debug si le 1 ne tombe pas.

Plus un test unitaire pur du helper dans `visitor/rewrite.rs` :
`rewrite_value_blocks` appelle bien `rewrite_block` sur un arm-body / Block expr
(compteur d'appels via un `HirStmtRewrite` factice — modèle `Marker` déjà présent
dans `rewrite.rs` mod tests).

### 5.2 Samples `.axle` (end-to-end). Dir `tests/samples/compile_pass/memory/`

`match_arm_owning_block_no_double_free.axle` (double-free → SIGSEGV, pattern
éprouvé cf. `owned_call_result_freed_once.axle` ; **syntaxe match-arm = la vraie
surface, ça parse**) :
```ts
// EXPECTED_EXIT: 0
// A2 regression: a `match` arm body block declares an owning Shared binding.
// Before the fix drop_insertion never descended into the arm body → leak; an
// inner alias → double-free (SIGSEGV). Looping crashes on any miscount.
class Cell {
    n: i32,
    constructor(v: i32) { this.n = v; }
}

fn pick(k: i32) : i32 {
    return match k {
        0 => { let s = new shared Cell(1); s.n },
        _ => { let s = new shared Cell(2); s.n },
    };
}

fn main() : i32 {
    let i : i32 = 0;
    let acc : i32 = 0;
    while (i < 200) {
        acc = acc + pick(i % 2);
        i = i + 1;
    }
    // 100 * 1 + 100 * 2 = 300
    return acc == 300 ? 0 : 1;
}
```

`match_arm_alias_no_double_free.axle` (alias interne `let q = p`) :
```ts
// EXPECTED_EXIT: 0
class Cell { n: i32, constructor(v: i32) { this.n = v; } }
fn pick(k: i32) : i32 {
    return match k {
        0 => { let p = new shared Cell(7); let q = p; q.n },
        _ => 0,
    };
}
fn main() : i32 {
    let i : i32 = 0;
    while (i < 200) { let _ = pick(0); i = i + 1; }
    return 0;
}
```
> ⚠️ Vérifier la syntaxe exacte d'un arm-body block + le séparateur (le parser
> tolère `=> { … }` sans virgule, cf. `patterns.rs:213-224`). Adapter `let _ =`
> si non supporté → `pick(0);`.

### 5.3 Observabilité de la fuite pure
Une fuite seule sort `0` (silencieux). Les samples ci-dessus ciblent le
**double-free** (SIGSEGV). Le garde-fou de la **fuite** est le test unitaire §5.1
(déterministe). Pas de compteur global (pattern non attesté dans le corpus).

### 5.4 Non-régression (CONV-034) — DOIVENT rester verts/rouges
- `drop_insertion::test_block_yielding_owned_local_emits_no_dec` **vert** (A1).
- `refcount_balance::test_balance_*` verts.
- Tous `tests/samples/compile_pass/memory/*` et `match_expr/*` verts.
- `tests/samples/compile_fail/ownership/*` **toujours `is_failed`**, mêmes
  diagnostics. **Option Y ne tourne qu'après `Ownership`** (refcount/drop sont
  après ownership dans le registry) → ownership voit la forme naturelle →
  **aucun risque** sur ces diagnostics (avantage net vs la rév. 1 qui tournait
  avant ownership).
- `crates/axle_sema/tests/invariants.rs` verts.
- `crates/axle_hir/src/visitor/rewrite.rs` tests existants verts.

---

## 6. Hors-P0 (notés, pas à faire)
- **B** — `let _ = builder.build_call(...)` (4 sites : `intrinsics/lifetime.rs:91,108`
  hints ; `vector_builtins/reduce.rs:182`, `fma.rs:124` réels) → helper
  `build_call_checked` (`From<BuilderError>` existe, `error/mod.rs:121`).
- **A.6** — `licm`/`async_lowering` : ré-auditer après P0 (les arm-bodies sont
  maintenant nettoyés ; vérifier que `licm`/normalize n'ont pas le même angle
  mort — ils pourraient le réutiliser via `rewrite_value_blocks` s'ils sont
  `HirStmtRewrite`).
- **C** (exceptions cross-module) / **D** (`defer` scope) : runtime/spec, hors P0.
- **`flush_scope_for_value_exit`** (audit §3.3) : NE PAS faire (A1 déjà correct).

---

## 7. Definition of done (au reset)
```
1. axle_hir/src/visitor/rewrite.rs  : + rewrite_value_blocks + rewrite_value_blocks_in_stmt   §3.1
   axle_hir/src/visitor/mod.rs       : + re-export
2. drop_insertion/mod.rs            : rewrite_block (descente)                                  §3.2
3. refcount_balance.rs              : impl HirStmtRewrite (override rewrite_block + descente)   §3.3
4. tests unitaires §5.1 (drop_insertion + visitor/rewrite)
5. samples §5.2 (vérifier syntaxe arm-body block)
6. cargo build -p axle_runtime ; cargo build -p axle_hir
7. cargo test -p axle_hir          (helper exhaustif compile + tests visitor)
8. cargo test -p axle_sema         (drop_insertion/refcount + invariants)
9. cargo test -p axle_cli --test integration   (corpus compile+run, double-free SIGSEGV)
10. for s in tools/check_*.sh; do bash "$s"; done
11. cargo clippy --workspace -- -D warnings ; cargo fmt --check
12. confirmer §5.4 (surtout compile_fail/ownership inchangés)
```

### Watchdogs / risques
- `rewrite_value_blocks` est **exhaustif** (pas de `_` fourre-tout sur
  `HirExprKind`) → respecte la discipline `walk_*` (CONV-003/028). Un nouveau
  variant casse le build → décision forcée. ✅
- `check_no_kind_match_outside_dispatcher.sh` vise `axle_codegen` ; ces edits sont
  en `axle_hir`/`axle_sema` → hors périmètre. ✅
- `check_file_lengths.sh` : `rewrite.rs` passe de ~282 à ~430 lignes (le helper
  exhaustif est gros). **À surveiller (<450)** — si dépassement, sortir
  `rewrite_value_blocks` dans un sous-module `visitor/value_blocks.rs` (re-export).
  ⚠️ **Point le plus probable de friction.**
- `CONV-021/023` : zéro unwrap/panic dans le code fourni. ✅
- `CONV-031` : commentaires intemporels (relus). ✅

---

## 8. Décisions ouvertes (par défaut tranchées ainsi)
1. **Emplacement de la fonction helper** : dans `rewrite.rs` (défaut) ou
   sous-module dédié si la limite 450 lignes saute (§7). → faire le sous-module
   seulement si `check_file_lengths.sh` rouspète.
2. **Étendue de la descente** : descendre dans **toutes** les positions (défaut,
   sûr car cleanup in-place) — couvre match/ternaire/`&&`/`??`/args. Pas de
   raison de restreindre.
3. **Helper de comptage du test** : affiner `count_decs_recursive` si le `1`
   n'apparaît pas là où attendu (le dec est un `Expression(RefcountDec)` dans
   l'arm-body après hoist).

> Si tu ne réponds rien : implémenter §3.1-3.3 tels quels, tests §5, valider §7.
> C'est le chemin minimal correct, vérifié contre les vrais types/parser.
```
