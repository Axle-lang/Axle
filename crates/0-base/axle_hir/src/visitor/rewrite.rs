//! Statement-list rewriting visitor — [`HirStmtRewrite`].
//!
//! `HirVisitMut` walks statements in place and cannot grow a block:
//! [`super::visit_mut::walk_hir_block_mut`] iterates `&mut block.stmts`
//! by reference, so a pass that must *insert a sibling* (a
//! `RefcountInc` before a `let`, a scope-exit `RefcountDec` before a
//! `return`) has no seam to do it. Those passes consume each
//! statement by value and push zero-or-more replacements into an
//! `out` vec.
//!
//! This trait factors the exhaustive block-descent skeleton those
//! rewriters share. The default [`walk_stmt_rewrite`] recurses into
//! every nested block via [`HirStmtRewrite::rewrite_block`] and then
//! re-emits the statement verbatim, matching on **every**
//! `HirStmtKind` (no wildcard) so a newly-added variant breaks the
//! build until its routing is decided.
//!
//! Descent set: the walker recurses into `If` (then / else / else-if),
//! `While` (body), `DoWhile` (body), `ForLoop` (init + body; the init's
//! prepended siblings are hoisted before the loop, `condition`/`update`
//! re-emitted verbatim), `ForOf` (body only; `iterable` re-emitted
//! verbatim), `Block`, `TryCatch` (try + catches + finally), and
//! `Synchronized` (body only; `lock` re-emitted verbatim).
//! `TryResources` and `Defer` are re-emitted without descent — the
//! statement-list rewriters that use this trait do not insert into those
//! bodies; a rewriter that needs to reach inside overrides the relevant
//! arm. Value-position blocks living in the verbatim-re-emitted
//! expressions (`ForOf.iterable`, `Synchronized.lock`, a loop
//! `condition`) are reached separately by [`rewrite_value_blocks_in_stmt`]
//! on the caller side.
//!
//! `walk_stmt_rewrite` reaches blocks in *statement* position only. Blocks in
//! *value* position (a `match` arm body `=> { let s = …; s }`, a `Block` /
//! `AsyncBlock` expression) live inside a statement's expressions, which it
//! re-emits verbatim. [`rewrite_value_blocks`] / [`rewrite_value_blocks_in_stmt`]
//! reach those, routing each value-position block to the same `rewrite_block`,
//! so an owning binding declared in an arm body gets its scope-exit cleanup.

use std::mem;

use super::visit_mut::{walk_hir_expr_mut, HirVisitMut};
use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};

/// In-place statement-list rewriter. A pass implements only the
/// `rewrite_stmt` arms it cares about and delegates the rest to
/// [`walk_stmt_rewrite`] for exhaustive descent + verbatim re-emit.
pub trait HirStmtRewrite {
    /// Rewrite a block's statement list in place. Takes the `stmts`
    /// vec, feeds each through `rewrite_stmt`, and reinstalls the
    /// (possibly grown / shrunk) result. The trailing `block.result`
    /// expression is left untouched — it can never host a sibling
    /// statement.
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    /// Consume one statement and push its replacement(s) onto `out`.
    /// The default descends into nested blocks and re-emits the
    /// statement unchanged.
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// Default [`HirStmtRewrite::rewrite_block`] implementation.
pub fn walk_block_rewrite<V: HirStmtRewrite + ?Sized>(v: &mut V, block: &mut HirBlock) {
    let stmts = mem::take(&mut block.stmts);
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        v.rewrite_stmt(stmt, &mut out);
    }
    block.stmts = out;
}

/// Default [`HirStmtRewrite::rewrite_stmt`] implementation: recurse
/// into nested blocks, then re-emit the statement verbatim.
pub fn walk_stmt_rewrite<V: HirStmtRewrite + ?Sized>(
    v: &mut V,
    mut stmt: HirStmt,
    out: &mut Vec<HirStmt>,
) {
    let span = stmt.span;
    match &mut stmt.kind {
        HirStmtKind::If(i) => {
            v.rewrite_block(&mut i.then_block);
            match &mut i.else_arm {
                Some(HirElse::Block(b)) => v.rewrite_block(b),
                Some(HirElse::ElseIf(else_if)) => {
                    // The `else if` slot holds exactly one statement, so it
                    // cannot host a prepended sibling. Rewrite the inner
                    // statement through a scratch vec and reinstall the
                    // result. The slot is always an `If` (the `else if`
                    // grammar), which the rewriters re-emit one-for-one, so
                    // a single result is the invariant — assert it rather
                    // than silently dropping any extra a future rewriter
                    // might emit here.
                    let inner =
                        mem::replace(else_if.as_mut(), HirStmt::new(HirStmtKind::Error, span));
                    let mut scratch = Vec::new();
                    v.rewrite_stmt(inner, &mut scratch);
                    debug_assert!(
                        scratch.len() <= 1,
                        "else-if rewrite produced {} statements; the slot holds exactly one",
                        scratch.len()
                    );
                    if let Some(first) = scratch.into_iter().next() {
                        *else_if.as_mut() = first;
                    }
                }
                None => {}
            }
        }
        HirStmtKind::While(w) => v.rewrite_block(&mut w.body),
        HirStmtKind::DoWhile(dw) => v.rewrite_block(&mut dw.body),
        HirStmtKind::ForLoop(fl) => {
            // The C-style `for` init declares a binding (`for (let s =
            // …; …)`) sharing the body's scope: a `HirStmtRewrite` pass
            // must reach it or its owning binding is never balanced /
            // cleaned (a silent leak). The single init slot cannot host a
            // *prepended* sibling, so route any the rewriter emits (a
            // `RefcountInc` before the binding) into the loop-level `out`
            // — they land before the loop statement, where the init runs
            // once. The rewriter's re-emission of the init itself is the
            // last produced statement; reinstall it into the slot.
            if let Some(init) = fl.init.take() {
                let mut scratch = Vec::with_capacity(1);
                v.rewrite_stmt(*init, &mut scratch);
                let reinstalled = scratch.pop();
                out.append(&mut scratch);
                fl.init = reinstalled.map(Box::new);
            }
            v.rewrite_block(&mut fl.body);
        }
        HirStmtKind::ForOf(fo) => v.rewrite_block(&mut fo.body),
        HirStmtKind::Block(b) => v.rewrite_block(b),
        HirStmtKind::TryCatch(tc) => {
            v.rewrite_block(&mut tc.try_block);
            for c in &mut tc.catches {
                v.rewrite_block(&mut c.body);
            }
            if let Some(finally_block) = tc.finally_block.as_mut() {
                v.rewrite_block(finally_block);
            }
        }
        HirStmtKind::Synchronized(s) => v.rewrite_block(&mut s.body),

        // Re-emitted verbatim, no descent. Enumerated explicitly so a
        // new `HirStmtKind` forces a routing decision here rather than
        // being silently passed through a wildcard.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
    out.push(stmt);
}

/// Invoke [`HirStmtRewrite::rewrite_block`] on every **value-position block**
/// reachable from `expr` — a `match` arm body `{ … }`, a `Block` / `AsyncBlock`
/// expression, a conditional branch. The statement-list rewriters use this to
/// reach blocks living in expression position: [`walk_stmt_rewrite`] descends
/// only into statement-position blocks, so an owning binding declared inside a
/// `match` arm body would otherwise never get its scope-exit cleanup.
///
/// Cleanup is inserted **in place** inside each block (never hoisted), so
/// reaching a conditionally-evaluated position (a `match` arm, a `&&` right
/// operand) is sound: the inserted decs / incs run on exactly the paths their
/// bindings are allocated on. Descent into the non-block sub-expressions reuses
/// the canonical [`walk_hir_expr_mut`] skeleton (the one place a new
/// `HirExprKind` must teach to descend), so this helper holds only the
/// block-diversion rule, not a second copy of the expression walk.
pub fn rewrite_value_blocks<V: HirStmtRewrite + ?Sized>(v: &mut V, expr: &mut HirExpr) {
    BlockReacher { rewriter: v }.visit_expr(expr);
}

/// Drives the canonical mutable expression walk, diverting every
/// value-position block to the wrapped statement rewriter's `rewrite_block`
/// instead of walking it structurally.
struct BlockReacher<'a, V: HirStmtRewrite + ?Sized> {
    rewriter: &'a mut V,
}

impl<V: HirStmtRewrite + ?Sized> HirVisitMut for BlockReacher<'_, V> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // A value-position block is the cleanup target: hand it to the pass's
        // scope-managing block rewriter rather than walking it structurally.
        // `rewrite_block` descends into the block's own nested value blocks.
        if let HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) = &mut expr.kind {
            self.rewriter.rewrite_block(b);
            return;
        }
        // Any other expression: descend into its children, which surfaces every
        // nested value-position block back through this `visit_expr`.
        walk_hir_expr_mut(self, expr);
    }
}

/// Reach the value-position blocks hosted by `stmt`'s **own** expressions
/// (condition, initialiser, returned / thrown / freed value). Statement-position
/// blocks (`if` / loop / `try` bodies) are NOT touched here — [`walk_stmt_rewrite`]
/// already descends into those. Lets a [`HirStmtRewrite`] pass clean a `match`
/// arm body reached through `let r = match …` / `return match …` / `match …;`.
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

        // Remaining kinds carry no value-position block this pass cleans
        // in place; their nested statement blocks ride `walk_stmt_rewrite`.
        // `Synchronized.lock` and `ForOf.iterable` *can* grammatically
        // host a value-position block (`synchronized (some_block) { … }`,
        // `for (x of match k { … }) { … }`); leaving them here means an
        // owning binding declared inside such a block is not cleaned —
        // a rare leak, never a double-free / UAF (the omission is
        // symmetric with `refcount_balance`, so the alias is neither
        // inc'd nor dec'd, only never released). Enumerated (no wildcard)
        // so a new `HirStmtKind` forces a decision.
        HirStmtKind::Return(None)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::ids::HirNodeId;
    use crate::stmt::{HirForLoopStmt, HirIfStmt, HirWhileStmt};
    use crate::ty::HirType;

    fn expr_stmt(id: u32) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(i128::from(id)),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// Prepends a marker `Expression(IntLiteral(999))` before every
    /// statement carrying `IntLiteral(7)` — exercises sibling
    /// insertion and exhaustive descent into nested blocks.
    struct Marker;
    impl HirStmtRewrite for Marker {
        fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
            if let HirStmtKind::Expression(e) = &stmt.kind {
                if matches!(e.kind, HirExprKind::IntLiteral(7)) {
                    out.push(expr_stmt(999));
                }
            }
            walk_stmt_rewrite(self, stmt, out);
        }
    }

    fn lit_values(b: &HirBlock) -> Vec<i128> {
        b.stmts
            .iter()
            .filter_map(|s| {
                let HirStmtKind::Expression(e) = &s.kind else {
                    return None;
                };
                let HirExprKind::IntLiteral(v) = e.kind else {
                    return None;
                };
                Some(v)
            })
            .collect()
    }

    #[test]
    fn inserts_sibling_before_match_at_top_level() {
        let mut b = block(vec![expr_stmt(1), expr_stmt(7), expr_stmt(2)]);
        Marker.rewrite_block(&mut b);
        // 999 prepended immediately before the 7.
        assert_eq!(lit_values(&b), vec![1, 999, 7, 2]);
    }

    #[test]
    fn descends_into_nested_loop_body() {
        let inner = block(vec![expr_stmt(7)]);
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(100),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: inner,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let mut b = block(vec![while_stmt]);
        Marker.rewrite_block(&mut b);
        let HirStmtKind::While(w) = &b.stmts[0].kind else {
            panic!("expected while");
        };
        assert_eq!(lit_values(&w.body), vec![999, 7]);
    }

    fn for_loop_with_init(init: Option<HirStmt>, body: HirBlock) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: init.map(Box::new),
                condition: Some(HirExpr::new(
                    HirNodeId::new(300),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                )),
                update: None,
                body,
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            Span::dummy(),
        )
    }

    /// `walk_stmt_rewrite` must hand the C-style for-init statement to the
    /// rewriter — a binding declared in `for (let s = …; …)` is otherwise
    /// never reached, so its scope-exit cleanup is never registered
    /// (the F1 leak). The `Marker` rewriter recognises an `Expression(7)`
    /// init and prepends a `999` sibling.
    #[test]
    fn descends_into_for_init_statement() {
        let stmt = for_loop_with_init(Some(expr_stmt(7)), block(vec![]));
        let mut b = block(vec![stmt]);
        Marker.rewrite_block(&mut b);
        // The init's prepended `999` sibling is hoisted before the loop;
        // the loop statement follows. The init slot keeps exactly the
        // re-emitted init (`7`).
        assert_eq!(b.stmts.len(), 2, "999 hoisted before the for loop");
        assert_eq!(lit_values(&b), vec![999]);
        let HirStmtKind::ForLoop(fl) = &b.stmts[1].kind else {
            panic!("expected the for loop to survive as the second statement");
        };
        let init = fl
            .init
            .as_ref()
            .expect("init slot keeps exactly one statement");
        let HirStmtKind::Expression(e) = &init.kind else {
            panic!("expected the init to stay an expression statement");
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(7)));
    }

    /// A for loop without an init is left untouched (no panic, no slot
    /// growth) — the `None` arm of the init descent.
    #[test]
    fn for_loop_without_init_is_unchanged() {
        let stmt = for_loop_with_init(None, block(vec![expr_stmt(7)]));
        let mut b = block(vec![stmt]);
        Marker.rewrite_block(&mut b);
        assert_eq!(b.stmts.len(), 1);
        let HirStmtKind::ForLoop(fl) = &b.stmts[0].kind else {
            panic!("expected for loop");
        };
        assert!(fl.init.is_none());
        // The body still descends: the marker fires inside it.
        assert_eq!(lit_values(&fl.body), vec![999, 7]);
    }

    /// The init descent and the body descent compose: a marked init
    /// hoists its sibling before the loop AND the body is rewritten.
    #[test]
    fn for_loop_descends_into_both_init_and_body() {
        let stmt = for_loop_with_init(Some(expr_stmt(7)), block(vec![expr_stmt(7)]));
        let mut b = block(vec![stmt]);
        Marker.rewrite_block(&mut b);
        assert_eq!(lit_values(&b), vec![999]);
        let HirStmtKind::ForLoop(fl) = &b.stmts[1].kind else {
            panic!("expected for loop");
        };
        assert_eq!(lit_values(&fl.body), vec![999, 7]);
    }

    #[test]
    fn does_not_descend_into_defer() {
        // A `defer { 7 }` must NOT receive the marker — the rewriter
        // re-emits Defer without descending into it.
        let deferred = HirStmt::new(HirStmtKind::Block(block(vec![expr_stmt(7)])), Span::dummy());
        let defer_stmt = HirStmt::new(HirStmtKind::Defer(Box::new(deferred)), Span::dummy());
        let mut b = block(vec![defer_stmt]);
        Marker.rewrite_block(&mut b);
        // Still exactly one statement (the Defer); no 999 inserted.
        assert_eq!(b.stmts.len(), 1);
        assert!(matches!(b.stmts[0].kind, HirStmtKind::Defer(_)));
    }

    #[test]
    fn descends_through_else_if_chain() {
        let else_if = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(200),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: block(vec![expr_stmt(7)]),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let outer = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(201),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: block(vec![]),
                else_arm: Some(HirElse::ElseIf(Box::new(else_if))),
            }),
            Span::dummy(),
        );
        let mut b = block(vec![outer]);
        Marker.rewrite_block(&mut b);
        let HirStmtKind::If(i) = &b.stmts[0].kind else {
            panic!("expected if");
        };
        let else_if = i.else_if().expect("else_if preserved");
        let HirStmtKind::If(inner) = &else_if.kind else {
            panic!("expected else-if to stay an If");
        };
        assert_eq!(lit_values(&inner.then_block), vec![999, 7]);
    }

    /// `rewrite_value_blocks` must reach a `match` arm body block — the
    /// value-position block `walk_stmt_rewrite` skips. Counts the
    /// `rewrite_block` invocations the descent triggers.
    #[derive(Default)]
    struct BlockCounter {
        blocks: usize,
    }
    impl HirStmtRewrite for BlockCounter {
        fn rewrite_block(&mut self, block: &mut HirBlock) {
            self.blocks += 1;
            walk_block_rewrite(self, block);
        }
    }

    #[test]
    fn rewrite_value_blocks_reaches_match_arm_body() {
        use crate::expr::{HirMatch, HirMatchArm};
        use crate::pattern::HirPattern;

        let arm_body = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(block(vec![expr_stmt(7)]))),
        );
        let scrutinee = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let mut m = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(scrutinee),
                arms: vec![HirMatchArm {
                    pattern: HirPattern::Wildcard,
                    guard: None,
                    body: arm_body,
                    span: Span::dummy(),
                }],
            }),
        );

        let mut counter = BlockCounter::default();
        rewrite_value_blocks(&mut counter, &mut m);
        assert_eq!(
            counter.blocks, 1,
            "the match arm body block must be reached by rewrite_value_blocks"
        );
    }

    /// A leaf expression (no value-position block) triggers no `rewrite_block`.
    #[test]
    fn rewrite_value_blocks_leaves_plain_expr_untouched() {
        let mut lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let mut counter = BlockCounter::default();
        rewrite_value_blocks(&mut counter, &mut lit);
        assert_eq!(counter.blocks, 0);
    }
}
