# PREPARED — Sécurité-mémoire promotion pile + ordonnancement pipeline sema

> **But de ce fichier.** Document d'implémentation prêt-à-poser. Au reset de crédit,
> dis simplement « lis ce `_prepared.md` et applique-le ». Chaque section donne le
> **fichier exact**, l'**ancre `old_string` → `new_string`** (déjà vérifiée contre
> l'arbre au moment de la rédaction), et le **code de test complet**. Reste à faire
> sur le moment : coller via `Edit`, lancer `cargo test`/clippy/fmt + les watchdogs,
> corriger les éventuels décalages d'ancre (refactors concurrents).
>
> Source : `securite-memoire-promotion-pile-et-pipeline-sema.md` (même dossier).
>
> **Garde-fou CONV à respecter en posant le code réel :**
> - `check_no_temporal_marker.sh` scanne `crates/` : **aucun** commentaire de code
>   ne doit contenir « BUG-01 », « audit », « sprint-03 », « no longer », etc. Les
>   commentaires des snippets ci-dessous sont **déjà rédigés timeless** — colle-les
>   tels quels. Les références BUG-0x ne vivent QUE dans la prose `.md`.
> - CONV-021/023 : zéro `unwrap`/`panic!` dans le code prod posé (le `internal_err`
>   de HARD-02 est la bonne forme).
> - CONV-024 : `Span::dummy()` autorisé uniquement en test (les tests escape
>   l'utilisent déjà via `sp()`).
> - CONV-008 : message HARD-02 centralisé dans `error::msg::*` (fait ci-dessous).
> - CONV-035 : maj du doc d'aire dans le même commit (BUG-02 → `sema/pipeline`).

---

## Ordre d'application (du plus sûr-impactant au durcissement)

| # | Tâche | Fichier(s) | Effort | Section |
|--:|-------|-----------|--------|---------|
| 1 | **BUG-01** stack : `Match` + `NullCoalesce` dans `visit_expr` **et** `mark_if_heap` | `escape/collector.rs` | XS | §1 |
| 2 | **BUG-01** arène : `Match` + `NullCoalesce` dans `FrameWalker::visit_expr` | `escape/arena/escape.rs` | XS | §2 |
| 3 | 4 tests non-régression escape | `escape/tests.rs` | S | §3 |
| 4 | **BUG-02** : gate post-checks/analyses/asserts sur `errors.is_empty()` | `pipeline/orchestrate.rs` | S | §4 |
| 5 | Tests BUG-02 (régression succès + smoke erreur) | `tests/` sema | S | §5 |
| 6 | **HARD-02** : `internal_err` sur branche `None` du `Defer` | `error/msg/invariants.rs` + `stmt/dispatcher.rs` | XS | §6 |
| 7 | **HARD-01** : doc invariant nom↔id + sample exception | `exception_check.rs` (doc) + `tests/samples/` | S | §7 |
| 8 | Maj doc d'aire (CONV-035) | `.claude/docs/sema/...`, `escape/mod.rs` `//!` | XS | §8 |

**Zéro feature.** Consolidation + fermeture de trous de sûreté uniquement.

---

## Faits confirmés par lecture de l'arbre (ancrage)

Structures HIR (exactes) :

```rust
// crates/axle_hir/src/expr/mod.rs
//   If(HirConditional), Ternary(HirConditional), Match(HirMatch), NullCoalesce(HirNullCoalesce)
// crates/axle_hir/src/expr/payloads.rs
pub struct HirNullCoalesce { pub lhs: Box<HirExpr>, pub rhs: Box<HirExpr> }
pub struct HirConditional  { pub cond: Box<HirExpr>, pub then_expr: Box<HirExpr>, pub else_expr: Box<HirExpr> }
pub struct HirMatch        { pub scrutinee: Box<HirExpr>, pub arms: Vec<HirMatchArm> }
pub struct HirMatchArm     { pub pattern: HirPattern, pub guard: Option<HirExpr>, pub body: HirExpr, pub span: Span }
```

Ré-exports crate-root OK (`crates/axle_hir/src/lib.rs`) : `HirMatch`, `HirMatchArm`,
`HirNullCoalesce`, `HirConditional`, `HirPattern`. `HirPattern::Wildcard` existe
(`pattern.rs:24`). `HirExprKind::IntLiteral(i64)` existe (utilisé dans les tests).

`analyses_run` est `pub` sur `HirProgram` (`program/mod.rs:225`) ; tous les champs de
`AnalysesRun` sont `pub` (`program/mod.rs:234`) → **observables sur le chemin succès**
(clé du test BUG-02). Champs post-check utiles : `alloc_routing`, `index_signedness`,
`inline_decision`, `subclass_closure`, `loop_shape`, `loop_unroll`, `purity`,
`termination`, `call_effects`, `tail_call`, `may_throw`, `param_abi_attrs`,
`load_abi_attrs`, `loop_arena_scope`, `main_signature`, `zero_init`, `ctor_init`,
`arena_usage`, `tail_expr`. Et déjà posés **avant** le gate (chemin pre-check) :
`returns_owned_string`, `ffi_string_ownership`.

Harnais escape existant (`escape/tests.rs`) : helpers `sp()`, `heap_node(id, ty)`,
`make_program_with_body(body)`. Patron `non_returned_heap_alloc_becomes_stack_alloc`
(promu) vs `returned_heap_alloc_stays_heap_alloc` (reste tas).

Harnais sema (`tests/mod.rs`) : `analyze_code(source) -> SemanticResult<HirProgram>`
(lex→parse→`analyze_with_opts(... with_require_main(false))`). Erreur **bloquante
post-lowering** fiable : `let x = "hello" - "world";` (type_check) — voir
`error_cases.rs:test_error_string_subtraction`.

`internal_err`, `msg` déjà importés dans `stmt/dispatcher.rs:18`.

---

## §1 — BUG-01 stack : `escape/collector.rs`

Deux éditions dans `crates/axle_sema/src/hir_passes/escape/collector.rs`.

### 1a — `visit_expr` : ajouter `Match`/`NullCoalesce` à côté de `Ternary | If`

**old_string** (fin de `visit_expr`, vérifié lignes ~287-293) :

```rust
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                self.mark_if_heap(&c.then_expr);
                self.mark_if_heap(&c.else_expr);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
```

**new_string** :

```rust
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                self.mark_if_heap(&c.then_expr);
                self.mark_if_heap(&c.else_expr);
            }
            // A `match` arm body is a value-producing position exactly like
            // an `if`/ternary branch: any `HeapAlloc` materialised there (or
            // a local holding one) flows out wherever the match value goes,
            // so it must stay heap-resident — promoting it would return a
            // pointer into the popped frame.
            HirExprKind::Match(m) => {
                for arm in &m.arms {
                    self.mark_if_heap(&arm.body);
                }
            }
            // `lhs ?? rhs` yields whichever operand is non-null; both are
            // value-producing positions, so both escape with the result.
            HirExprKind::NullCoalesce(nc) => {
                self.mark_if_heap(&nc.lhs);
                self.mark_if_heap(&nc.rhs);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
```

### 1b — `mark_if_heap` : ajouter les mêmes (ceinture + bretelles)

> Pourquoi aussi ici : quand le `match`/`??` est **directement** la valeur d'un point
> d'échappement (`return match …`, `throw match …`, `field = match …`), c'est
> `mark_if_heap(match_expr)` qui est appelé. `visit_expr` finit par couvrir le cas via
> le walk, mais traiter le pelage à la position d'échappement est plus robuste face à
> un futur point d'échappement qui n'appellerait pas `walk` derrière.

**old_string** (fin de `mark_if_heap`, vérifié lignes ~82-85) :

```rust
            HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
            _ => {}
        }
    }
```

**new_string** :

```rust
            HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
            // A `match` / `??` directly in an escape position propagates the
            // escape into each value-producing operand.
            HirExprKind::Match(m) => {
                for arm in &m.arms {
                    self.mark_if_heap(&arm.body);
                }
            }
            HirExprKind::NullCoalesce(nc) => {
                self.mark_if_heap(&nc.lhs);
                self.mark_if_heap(&nc.rhs);
            }
            _ => {}
        }
    }
```

> Note : on ne marque **pas** `arm.guard` (booléen, pas une valeur sortante) ni
> `m.scrutinee` (consommé par le match, pas retourné). `Block` est déjà couvert par
> `visit_block` (qui pèle `block.result`), donc inutile de l'ajouter.

---

## §2 — BUG-01 arène : `escape/arena/escape.rs`

Une édition dans `crates/axle_sema/src/hir_passes/escape/arena/escape.rs`,
`FrameWalker::visit_expr`, à côté du bras `Ternary | If` (vérifié lignes ~348-353).
**Seul `visit_expr` est touché** (parallèle exact du traitement If/Ternary de l'arène,
qui ne vit que dans `visit_expr`, pas dans `collect_alloc_ids`).

**old_string** :

```rust
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                // Conservative: the conditional's value might flow
                // anywhere the parent context expects. Mark as frame.
                self.mark_frame(&c.then_expr);
                self.mark_frame(&c.else_expr);
            }
```

**new_string** :

```rust
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                // Conservative: the conditional's value might flow
                // anywhere the parent context expects. Mark as frame.
                self.mark_frame(&c.then_expr);
                self.mark_frame(&c.else_expr);
            }
            // A `match` arm body can flow out of the frame just like a
            // conditional branch; an arena pointer reaching there would be
            // reset under a still-live reference. Keep every arm value
            // frame-escaping (mirror of the STACK pass in `escape/collector.rs`).
            HirExprKind::Match(m) => {
                for arm in &m.arms {
                    self.mark_frame(&arm.body);
                }
            }
            HirExprKind::NullCoalesce(nc) => {
                self.mark_frame(&nc.lhs);
                self.mark_frame(&nc.rhs);
            }
```

---

## §3 — Tests non-régression escape : `escape/tests.rs`

Ajouter **à la fin** de `crates/axle_sema/src/hir_passes/escape/tests.rs` (avant la
dernière `}` du module n'est pas nécessaire — c'est un fichier de fns `#[test]`
top-level ; colle juste à la fin du fichier). Helpers `sp()`, `heap_node`,
`make_program_with_body` déjà en scope dans ce module.

> ⚠️ Le 4e test (`..._conservatively_not_stack_promoted`) **asserte que l'alloc reste
> tas même non-retournée** : le correctif est volontairement pessimiste (identique à
> `if`/ternary). C'est conscient et documenté — on ne « régresse » pas une optim
> existante, on étend la même prudence à `match`/`??`.

```rust
// ── BUG-01 regression: escape through `match` arms and `??` ────────────

/// Helper: wrap `body_expr` as the function's `return` value and run the
/// stack-promotion pass, returning the rewritten program.
#[cfg(test)]
fn promote_returning(body_expr: HirExpr) -> HirProgram {
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Return(Some(body_expr)), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    promote_stack_allocations(&mut prog);
    prog
}

/// `return match k { _ => new T() };` — the arm body's alloc escapes the
/// frame via the returned match value, so it must stay HeapAlloc.
#[test]
fn returned_heap_alloc_via_match_arm_stays_heap_alloc() {
    use axle_hir::{HirMatch, HirMatchArm, HirPattern};
    let ty = TypeId::new(0);
    let scrutinee = HirExpr::new(HirNodeId::new(40), sp(), HirType::I32, HirExprKind::IntLiteral(0));
    let arm = HirMatchArm {
        pattern: HirPattern::Wildcard,
        guard: None,
        body: heap_node(41, ty),
        span: sp(),
    };
    let m = HirExpr::new(
        HirNodeId::new(42),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::Match(HirMatch { scrutinee: Box::new(scrutinee), arms: vec![arm] }),
    );
    let prog = promote_returning(m);
    let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Return");
    };
    let HirExprKind::Match(mm) = &e.kind else { panic!("expected Match") };
    assert!(
        matches!(mm.arms[0].body.kind, HirExprKind::HeapAlloc(_)),
        "match-arm alloc returned from the fn must stay HeapAlloc; got {:?}",
        mm.arms[0].body.kind
    );
}

/// `let a = new T(); return match k { _ => a };` — the arm body is a local
/// whose `let`-origin is a HeapAlloc; returning it via a match arm escapes,
/// so the origin alloc must stay HeapAlloc.
#[test]
fn returned_local_via_match_arm_keeps_origin_heap() {
    use axle_common::Mutability;
    use axle_hir::{HirMatch, HirMatchArm, HirPattern, HirVariableDecl, LocalId};
    let ty = TypeId::new(0);
    let a = LocalId::new(0);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    let decl_a = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: a,
            name: "a".into(),
            ty: owned_ty.clone(),
            mutability: Mutability::Mutable,
            init: Some(heap_node(50, ty)),
        }),
        sp(),
    );
    let arm = HirMatchArm {
        pattern: HirPattern::Wildcard,
        guard: None,
        body: HirExpr::new(HirNodeId::new(51), sp(), owned_ty.clone(), HirExprKind::Local(a)),
        span: sp(),
    };
    let scrutinee = HirExpr::new(HirNodeId::new(52), sp(), HirType::I32, HirExprKind::IntLiteral(0));
    let m = HirExpr::new(
        HirNodeId::new(53),
        sp(),
        owned_ty,
        HirExprKind::Match(HirMatch { scrutinee: Box::new(scrutinee), arms: vec![arm] }),
    );
    let body = HirBlock::new(
        vec![decl_a, HirStmt::new(HirStmtKind::Return(Some(m)), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    promote_stack_allocations(&mut prog);
    let HirStmtKind::VariableDecl(v) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected VariableDecl");
    };
    let init = v.init.as_ref().expect("a init");
    assert!(
        matches!(init.kind, HirExprKind::HeapAlloc(_)),
        "local returned through a match arm must keep its origin HeapAlloc; got {:?}",
        init.kind
    );
}

/// `return maybe ?? new T();` — the rhs of `??` is a value-producing
/// operand that escapes with the result, so it must stay HeapAlloc.
#[test]
fn returned_heap_alloc_via_null_coalesce_stays_heap_alloc() {
    use axle_hir::{HirNullCoalesce, LocalId};
    let ty = TypeId::new(0);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    let lhs = HirExpr::new(HirNodeId::new(60), sp(), owned_ty.clone(), HirExprKind::Local(LocalId::new(0)));
    let rhs = heap_node(61, ty);
    let nc = HirExpr::new(
        HirNodeId::new(62),
        sp(),
        owned_ty,
        HirExprKind::NullCoalesce(HirNullCoalesce { lhs: Box::new(lhs), rhs: Box::new(rhs) }),
    );
    let prog = promote_returning(nc);
    let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Return");
    };
    let HirExprKind::NullCoalesce(n) = &e.kind else { panic!("expected NullCoalesce") };
    assert!(
        matches!(n.rhs.kind, HirExprKind::HeapAlloc(_)),
        "`??` rhs returned from the fn must stay HeapAlloc; got {:?}",
        n.rhs.kind
    );
}

/// Conservative-pessimism guard: a `match` whose value is discarded (used
/// as a statement-expression) still keeps its arm allocs heap-resident —
/// the same prudence applied to `if`/ternary branches. Documents that
/// `match`-arm allocs are intentionally never stack-promoted.
#[test]
fn match_arm_alloc_is_conservatively_not_stack_promoted() {
    use axle_hir::{HirMatch, HirMatchArm, HirPattern};
    let ty = TypeId::new(0);
    let scrutinee = HirExpr::new(HirNodeId::new(70), sp(), HirType::I32, HirExprKind::IntLiteral(0));
    let arm = HirMatchArm {
        pattern: HirPattern::Wildcard,
        guard: None,
        body: heap_node(71, ty),
        span: sp(),
    };
    let m = HirExpr::new(
        HirNodeId::new(72),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::Match(HirMatch { scrutinee: Box::new(scrutinee), arms: vec![arm] }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(m), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    promote_stack_allocations(&mut prog);
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Expression");
    };
    let HirExprKind::Match(mm) = &e.kind else { panic!("expected Match") };
    assert!(
        matches!(mm.arms[0].body.kind, HirExprKind::HeapAlloc(_)),
        "match-arm allocs are conservatively kept on the heap; got {:?}",
        mm.arms[0].body.kind
    );
}
```

> Si un test rougit côté **imports** : tous les types viennent de `axle_hir::{…}` et
> `axle_common::Mutability`. `HirType`, `HirExpr`, `HirExprKind`, `HirNodeId`,
> `TypeId`, `HirBlock`, `HirStmt`, `HirStmtKind` sont déjà importés en tête de
> `tests.rs`. Les `use` locaux dans chaque fn couvrent le reste.

---

## §4 — BUG-02 : gate tardif dans `pipeline/orchestrate.rs`

Fichier `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs`, méthode `run()`.
Le seul verrou actuel est à la frontière de lowering (l.133). On ajoute un **second
gate** après `run_blocking_checks` + `run_ffi_string_ownership` : plus aucune
transformation/analyse/assertion ne tourne une fois `self.errors` non vide.

`run_ffi_string_ownership` **reste avant** le gate (read-only, inoffensif sur un HIR
sémantiquement invalide mais structurellement sain ; ainsi son bit reste posé pour
tout consommateur du chemin pré-async). `lower_async` garde sa garde interne
(`errors.is_empty() && inline_trivial`) — redondante mais inoffensive sous le nouveau
gate.

**old_string** (vérifié lignes ~155-169) :

```rust
            self.run_blocking_checks();
            // FFI-string ownership MUST run before async lowering: it
            // matches `let x : String = <native call>`, but lowering rewrites
            // that into a frame-field store the matcher can't see. Flagging
            // the locals here lets `async_lowering` record which frame fields
            // own a string so the coroutine frees them at completion / cancel
            // (otherwise every owned string in an `async fn` leaks).
            self.run_ffi_string_ownership();
            self.lower_async();
            self.run_post_check();
            self.run_analyses();
            self.assert_invariants();
            if self.errors.is_empty() {
                return Ok(self.ctx.program);
            }
```

**new_string** :

```rust
            self.run_blocking_checks();
            // FFI-string ownership MUST run before async lowering: it
            // matches `let x : String = <native call>`, but lowering rewrites
            // that into a frame-field store the matcher can't see. Flagging
            // the locals here lets `async_lowering` record which frame fields
            // own a string so the coroutine frees them at completion / cancel
            // (otherwise every owned string in an `async fn` leaks). Read-only,
            // so it is safe to run before the post-check gate even on a HIR a
            // blocking check has rejected.
            self.run_ffi_string_ownership();

            // Once a blocking check reports an error the HIR is known invalid.
            // The optimisation / analysis / assertion phases assume invariants
            // those checks establish, so running them on a rejected program is
            // wasted work at best and a debug-assert crash at worst. Nothing
            // past this point runs unless `self.errors` is empty — when it is,
            // the program is returned with every late phase having run.
            if self.errors.is_empty() {
                self.lower_async();
                self.run_post_check();
                self.run_analyses();
                self.assert_invariants();
                return Ok(self.ctx.program);
            }
```

> La structure reste valide : le `if self.errors.is_empty()` externe (l.133) enveloppe
> tout ; le nouveau `if` interne `return Ok`. À sa sortie (errors non vide), on tombe
> sur `sort_errors(&mut self.errors); Err(self.errors)` inchangé.

### 4b (optionnel, recommandé) — doc-comment de `run()`

Affiner la doc de la méthode pour refléter les **deux** gates (CONV-035, cohérence).

**old_string** (lignes ~121-123) :

```rust
    /// Drive the full pipeline: name registration always runs; the
    /// optimise / check / analyse phases run only when the pre-pass
    /// left no errors; diagnostics are sorted on every exit path.
```

**new_string** :

```rust
    /// Drive the full pipeline: name registration always runs. Two gates
    /// guard the rest — the optimise/escape half runs only when lowering
    /// left no errors, and the post-check transforms / analyses / debug
    /// invariant asserts run only when the blocking checks then left no
    /// errors. Diagnostics are sorted on every exit path.
```

---

## §5 — Tests BUG-02 : `crates/axle_sema/src/tests/`

Le programme est *consommé* sur le chemin `Err` (impossible d'inspecter
`analyses_run` après un rejet). On teste donc :

1. **Régression (chemin succès, observable)** — un programme valide renvoie `Ok` ET
   les bits post-check de `analyses_run` sont tous `true`. C'est le garde critique :
   le risque du fix est de *sauter une analyse sur le succès*. Ce test l'attrape.
2. **Smoke (chemin erreur)** — un programme à erreur **bloquante post-lowering**
   (`"hello" - "world"`) renvoie `Err` sans paniquer. En build debug, si
   `assert_invariants` tournait sur le HIR rejeté et trippait, le test paniquerait :
   il couvre donc indirectement que les asserts ne tournent plus sur le chemin erreur.

Ajouter un module `mod pipeline_gating;` dans `tests/mod.rs` :

**Edit `tests/mod.rs`** — old_string :

```rust
mod core;
mod error_cases;
mod invariants;
mod workspace;
```

new_string :

```rust
mod core;
mod error_cases;
mod invariants;
mod pipeline_gating;
mod workspace;
```

**Nouveau fichier** `crates/axle_sema/src/tests/pipeline_gating.rs` :

```rust
//! Pipeline gating — the post-blocking-check phases (optimise / analyse /
//! invariant asserts) run only when no error was reported. Verified two
//! ways: the success path leaves every post-check analysis bit set, and a
//! program with a blocking error is rejected cleanly without running (or
//! crashing on) those phases.

use super::analyze_code;

/// Success path: a valid program returns `Ok` and every post-check analysis
/// has run (its `analyses_run` bit is set). Guards that the post-check gate
/// never skips an analysis on a clean program.
#[test]
fn test_pipeline_clean_program_runs_all_post_check_analyses() {
    let prog = analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
         fn main() : void { let x : i32 = add(1, 2); }",
    )
    .expect("valid program must analyze to Ok");

    let ar = prog.analyses_run;
    // A representative spread of post-check analyses (run_analyses) — if the
    // gate wrongly skipped them on success, these would be false.
    assert!(ar.alloc_routing, "alloc_routing must run on the success path");
    assert!(ar.index_signedness, "index_signedness must run on the success path");
    assert!(ar.inline_decision, "inline_decision must run on the success path");
    assert!(ar.subclass_closure, "subclass_closure must run on the success path");
    assert!(ar.call_effects, "call_effects must run on the success path");
    assert!(ar.may_throw, "may_throw must run on the success path");
    // Pre-gate analyses stay set too.
    assert!(ar.returns_owned_string, "returns_owned_string runs before the gate");
    assert!(ar.ffi_string_ownership, "ffi_string_ownership runs before the gate");
}

/// Error path: a blocking type error (string subtraction) is reported after
/// lowering succeeds. The pipeline must return `Err` and must not run — nor
/// crash on — the post-check phases / debug invariant asserts on the
/// rejected HIR. Reaching the assertion below (no panic in a debug test run)
/// is itself the coverage.
#[test]
fn test_pipeline_blocking_error_skips_post_check_without_panic() {
    let result = analyze_code(
        "fn main() : void { let x = \"hello\" - \"world\"; }",
    );
    assert!(
        result.is_err(),
        "string subtraction must be rejected by a blocking check"
    );
}
```

> ⚠️ **À vérifier au moment de poser** : que `add`/`main` ci-dessus suffisent à flipper
> `inline_decision`/`subclass_closure`. Si un de ces bits reste `false` sur un
> programme minimal (analyse qui ne marque que sous condition), **retire-le** de
> l'assert ou enrichis le programme (ex. ajoute une classe + méthode pour
> `subclass_closure`). Le cœur du test = les bits **doivent** être posés sur le succès.
> Garder au minimum `alloc_routing` + `index_signedness` + `call_effects` (toujours
> exécutés par `run_all`).

---

## §6 — HARD-02 : `Defer` no-op silencieux → `internal_err`

### 6a — Constante message (CONV-008)

Fichier `crates/axle_codegen/src/error/msg/invariants.rs`. Ajouter après
`FLOAT_BITS_NON_F32_F64` (l.~107).

**old_string** :

```rust
pub const FLOAT_BITS_NON_F32_F64: &str =
    "float_bits: Axle's HIR only emits F32 / F64 — an unexpected float type \
     (f16 / f128 / bfloat) reached codegen, which means a sema invariant broke";
```

**new_string** :

```rust
pub const FLOAT_BITS_NON_F32_F64: &str =
    "float_bits: Axle's HIR only emits F32 / F64 — an unexpected float type \
     (f16 / f128 / bfloat) reached codegen, which means a sema invariant broke";
pub const DEFER_WITHOUT_FRAME: &str =
    "internal: `defer` reached codegen with no enclosing defer frame — \
     emit_body pushes exactly one frame per function body before lowering, \
     so a missing frame is a broken push/pop discipline, not a user error";
```

### 6b — Dispatcher

Fichier `crates/axle_codegen/src/hir_codegen/stmt/dispatcher.rs`, bras `Defer`
(l.~148-156). `internal_err` + `msg` déjà importés (l.18).

**old_string** :

```rust
        HirStmtKind::Defer(inner) => {
            // Push onto the current function's defer frame. Flushed
            // in LIFO order by `lower_return` / `emit_body` fallback.
            if let Some(frame) = cg.state.scopes.defer_stack.last_mut() {
                frame.push((**inner).clone());
            }
            // Statement itself emits no IR — the body is deferred.
            Ok(())
        }
```

**new_string** :

```rust
        HirStmtKind::Defer(inner) => {
            // Push onto the current function's defer frame. Flushed
            // in LIFO order by `lower_return` / `emit_body` fallback.
            // `emit_body` pushes exactly one frame per function body before
            // lowering, so a missing frame means the push/pop discipline
            // broke — fail loudly rather than silently dropping the deferred
            // body (a leaked resource / never-released lock).
            let Some(frame) = cg.state.scopes.defer_stack.last_mut() else {
                return Err(internal_err(msg::DEFER_WITHOUT_FRAME));
            };
            frame.push((**inner).clone());
            // Statement itself emits no IR — the body is deferred.
            Ok(())
        }
```

> Aucun test dédié requis (branche non atteignable par construction — invariant
> push/pop dans `emit_body.rs:116/134`). L'audit (§6) note un test possible « le
> chemin `None` renvoie `internal_err` », mais il faudrait fabriquer un
> `ProgramCodegen` avec `defer_stack` vide, ce qui est lourd. **À trancher** : si le
> harnais codegen le permet facilement, l'ajouter ; sinon, le `internal_err` suffit
> comme garde (coût nul sur le chemin nominal). Priorité basse.

---

## §7 — HARD-01 : invariant nom↔id exceptions (doc + sample)

Durcissement, pas un bug. Deux livrables.

### 7a — Commentaire d'invariant

Fichier `crates/axle_sema/src/hir_checks/exception_check.rs`. Ajouter au `//!` de
tête (ou près de `CHECKED_EXCEPTION_NAMES`, l.~261) un paragraphe timeless :

```rust
//! Invariant (sema ↔ codegen): exception *coverage* is decided here by name
//! membership (`naming::CHECKED_EXCEPTION_NAMES`, `is_covered_chain`), while
//! codegen decides *catch* by `TypeId` subclass closure
//! (`HirProgram::catch_closure`). The two identity models must stay
//! equivalent: the id-based `class_is_throwable` gate runs upstream of the
//! name match for both `throw` and `catch`, and cross-module id divergence is
//! reconciled by `axle_native_throw(name, …)`. A user subtype of a stdlib
//! exception caught by a parent must compile and run — see
//! `tests/samples/compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`.
```

> Vérifier le nom exact de la constante (`naming::CHECKED_EXCEPTION_NAMES`) et l'API
> `HirProgram::catch_closure` au moment de poser — citer la vraie cible (CONV-036).

### 7b — Sample compile_pass

Nouveau fichier `tests/samples/compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`.
Patron calqué sur `native_throw_through_callee.axle` (en-tête `// EXPECTED_EXIT:`).

```axle
// EXPECTED_EXIT: 0
// A user class extending a stdlib exception, thrown and caught by a parent
// type, must compile and run: it pins that sema's name-based coverage check
// and codegen's id-based catch closure stay aligned across the
// user/stdlib type boundary. If they drift, the throw either fails to type
// (sema) or escapes the parent catch (codegen) — exit 2.

class MyIO extends IOException {}

fn boom() : void throws IOException {
    throw new MyIO();
}

fn main() : i32 {
    try {
        boom();
        return 2;            // not thrown — coverage drift
    } catch e : Exception {  // parent catches the user subtype
        return 0;
    }
}
```

> ⚠️ **À vérifier** : que `class MyIO extends IOException {}` (sous-typage utilisateur
> d'une exception **stdlib**) est supporté par le front-end, et que `IOException` /
> `Exception` sont dans le prélude testable. Si non supporté → placer le sample dans
> `tests/samples/pending_features/` à la place et noter pourquoi (CONV-034 : tout
> changement de corpus se justifie). Tester localement :
> `cargo run -p axle_cli -- build <ce_fichier>.axle && ./a.out; echo $?` → attendre 0.
> Choisir une vraie exception stdlib `throws`-déclarable (cf.
> `native_throw_through_callee.axle` qui utilise `IOException` via `std::net::Socket`).

---

## §8 — Maj doc d'aire (CONV-035)

- `crates/axle_sema/src/hir_passes/escape/mod.rs` `//!` : la liste « positions qui
  forcent l'escape » (lignes ~12-23) énumère « as either branch of a `Ternary`/`If` ».
  Ajouter une puce :

  **old_string** :
  ```rust
  //!    - Materialised as either branch of a `Ternary` / `If`
  //!      expression
  ```
  **new_string** :
  ```rust
  //!    - Materialised as either branch of a `Ternary` / `If`
  //!      expression, any arm body of a `Match`, or either operand
  //!      of a `??` (NullCoalesce)
  ```

- `.claude/docs/sema/pipeline/overview.md` : la prose présente les phases
  optimise/check/analyse comme « gated on `errors.is_empty()` » — exact pour le 1er
  gate seulement. Corriger pour décrire **les deux** gates (post-lowering +
  post-blocking-checks). **À lire/éditer sur le moment** (non lu ici) — chercher la
  section « gating » / « errors.is_empty ».

---

## Définition de done (à exécuter après avoir posé le code)

```bash
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18

# 1. ciblé escape + sema
cargo test -p axle_sema escape
cargo test -p axle_sema pipeline_gating

# 2. workspace complet
cargo test --workspace

# 3. corpus compile-and-run (anti-double-free / UAF) — couvre BUG-01 e2e
cargo test -p axle_cli --test integration

# 4. lint + format
cargo clippy --workspace -- -D warnings
cargo fmt --check

# 5. tous les watchdogs (aucun marqueur temporel, pas d'unwrap, etc.)
for s in tools/check_*.sh; do bash "$s"; done
```

**Vert attendu partout.** Points de vigilance :
- `check_no_temporal_marker.sh` : rouge si un commentaire posé contient un marqueur
  (re-lis les snippets — ils sont clean).
- `check_no_panic_family.sh` : le `internal_err` HARD-02 est conforme (pas de
  `panic!`/`unreachable!`).
- Si une **ancre `old_string` ne matche pas** (refactor concurrent d'un autre agent
  pendant la session parallèle) : re-`grep` la fonction concernée et ré-aligne ; la
  logique du fix est invariante (ajouter `Match`/`NullCoalesce` là où `Ternary|If`
  est traité ; gate sur `errors.is_empty()`).
- Le sample HARD-01 peut basculer `pending_features` si le sous-typage stdlib n'est
  pas supporté — ne pas rougir le corpus pour ça.

## Résumé fichiers touchés (au moment réel)

| Fichier | Nature | Tâche |
|---|---|---|
| `crates/axle_sema/src/hir_passes/escape/collector.rs` | 2 Edits | BUG-01 |
| `crates/axle_sema/src/hir_passes/escape/arena/escape.rs` | 1 Edit | BUG-01 |
| `crates/axle_sema/src/hir_passes/escape/tests.rs` | append 4 tests + helper | BUG-01 |
| `crates/axle_sema/src/hir_passes/escape/mod.rs` | 1 Edit (`//!`) | §8 |
| `crates/axle_sema/src/hir_builder/pipeline/orchestrate.rs` | 1-2 Edits | BUG-02 |
| `crates/axle_sema/src/tests/mod.rs` | 1 Edit | BUG-02 |
| `crates/axle_sema/src/tests/pipeline_gating.rs` | **nouveau** | BUG-02 |
| `crates/axle_codegen/src/error/msg/invariants.rs` | 1 Edit | HARD-02 |
| `crates/axle_codegen/src/hir_codegen/stmt/dispatcher.rs` | 1 Edit | HARD-02 |
| `crates/axle_sema/src/hir_checks/exception_check.rs` | 1 Edit (`//!`) | HARD-01 |
| `tests/samples/compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle` | **nouveau** | HARD-01 |
| `.claude/docs/sema/pipeline/overview.md` | prose | §8 |
</content>
</invoke>
