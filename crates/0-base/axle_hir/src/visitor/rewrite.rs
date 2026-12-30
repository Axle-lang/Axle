//! Statement-list rewriting visitor — [`HirStmtRewrite`].
//!
//! [`HirVisitMut`] walks statements in place and cannot grow a block:
//! [`super::visit_mut::walk_hir_block_mut`] iterates `&mut block.stmts` by
//! reference, so a pass that must *insert a sibling* (a `RefcountInc` before a
//! `let`, a scope-exit `RefcountDec` before a `return`) has no seam to do it.
//! Those passes consume each statement by value and push zero-or-more
//! replacements into an `out` vec.
//!
//! This trait factors the exhaustive block-descent skeleton those rewriters
//! share. The default [`walk_stmt_rewrite`] recurses into every nested block
//! via [`HirStmtRewrite::rewrite_block`] and then re-emits the statement
//! verbatim, matching on **every** [`HirStmtKind`] (no wildcard) so an added
//! variant breaks the build until its routing is decided.
//!
//! Descent set: the walker recurses into `If` (then / else / else-if),
//! `While` (body), `DoWhile` (body), `ForLoop` (init + body; the init's
//! prepended siblings are hoisted before the loop, `condition`/`update`
//! re-emitted verbatim), `ForOf` (body only; `iterable` re-emitted
//! verbatim), `Block`, `TryCatch` (try + catches + finally),
//! `Synchronized` (body only; `lock` re-emitted verbatim), and `Defer`.
//!
//! What a rewriter adds to a deferred statement stays inside the `defer`, so it
//! runs at each way out and never where the `defer` is registered.
//!
//! Value-position blocks living in the verbatim-re-emitted expressions
//! (`ForOf.iterable`, `Synchronized.lock`, a loop `condition`) are reached
//! separately by [`rewrite_value_blocks_in_stmt`] on the caller side.
//!
//! `walk_stmt_rewrite` reaches blocks in *statement* position only. Blocks in
//! *value* position (a `match` arm body `=> { let s = …; s }`, a `Block`
//! expression) live inside a statement's expressions, which it
//! re-emits verbatim. [`rewrite_value_blocks`] / [`rewrite_value_blocks_in_stmt`]
//! reach those, routing each value-position block to the same `rewrite_block`,
//! so an owning binding declared in an arm body gets its scope-exit cleanup.
//!
//! A `match` is diverted as a whole to [`HirStmtRewrite::rewrite_match`], so a
//! pass that files cleanup for the bindings a *pattern* introduces has one seam
//! per arm rather than only the arm bodies that happen to be blocks.
//!
//! [`walk_block_rewrite`] closes by handing the block's own value expression to
//! [`HirStmtRewrite::rewrite_block_result`]. A rewriter keyed on a *statement
//! shape* implements it: `{ self.data[i] = v }` parks that store in the value
//! position, where the statement walk cannot see it.

use std::mem;

use super::visit_mut::HirVisitMut;
use super::walk_expr_mut::walk_hir_expr_mut;
use crate::expr::{HirExpr, HirExprKind, HirMatch};
use crate::pattern::HirPattern;
use crate::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};

/// In-place statement-list rewriter. A pass implements only the
/// `rewrite_stmt` arms it cares about and delegates the rest to
/// [`walk_stmt_rewrite`] for exhaustive descent + verbatim re-emit.
pub trait HirStmtRewrite {
    /// Rewrite a block's statement list in place. Takes the `stmts`
    /// vec, feeds each through `rewrite_stmt`, and reinstalls the
    /// (possibly grown / shrunk) result.
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    /// Rewrite a block's **value position** expression — the trailing
    /// `block.result`, evaluated after every statement and never a
    /// statement itself.
    ///
    /// A rewriter that reacts to a *statement shape* must implement this too:
    /// `{ self.data[i] = v }` parks that store in the value position, where
    /// [`walk_stmt_rewrite`] cannot see it, so a pass that inserts before such
    /// a store (a reclaim, a refcount inc) would silently skip it.
    ///
    /// The default does nothing — a rewriter inserting a sibling prepends to
    /// `block.stmts`, which the value expression still follows.
    fn rewrite_block_result(&mut self, _block: &mut HirBlock) {}

    /// Consume one statement and push its replacement(s) onto `out`.
    /// The default descends into nested blocks and re-emits the
    /// statement unchanged.
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        walk_stmt_rewrite(self, stmt, out);
    }

    /// Rewrite a `match` expression's **arm bodies** — the value-position
    /// blocks [`walk_stmt_rewrite`] cannot reach, and the seam an arm-scoped
    /// binding needs.
    ///
    /// The default routes the pattern bounds, the scrutinee, each guard and
    /// each body through [`rewrite_value_blocks`], which is the descent a pass
    /// that does not care about arms sees.
    fn rewrite_match(&mut self, m: &mut HirMatch) {
        walk_match_value_blocks(self, m);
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
    v.rewrite_block_result(block);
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
            i.else_arm = match i.else_arm.take() {
                Some(HirElse::Block(mut b)) => {
                    v.rewrite_block(&mut b);
                    Some(HirElse::Block(b))
                }
                Some(HirElse::ElseIf(else_if)) => {
                    // The `else if` slot holds exactly one statement, so it
                    // cannot host a prepended sibling. A rewriter that emits
                    // more (a hoisted `let` ahead of the nested `if`) turns the
                    // arm into a block holding them, which runs the same code in
                    // the same order and drops nothing.
                    let mut scratch = Vec::new();
                    v.rewrite_stmt(*else_if, &mut scratch);
                    Some(match scratch.len() {
                        1 => scratch
                            .pop()
                            .map(|only| HirElse::ElseIf(Box::new(only)))
                            .unwrap_or_else(|| HirElse::Block(HirBlock::new(Vec::new(), span))),
                        _ => HirElse::Block(HirBlock::new(scratch, span)),
                    })
                }
                None => None,
            };
        }
        HirStmtKind::While(w) => v.rewrite_block(&mut w.body),
        HirStmtKind::DoWhile(dw) => v.rewrite_block(&mut dw.body),
        HirStmtKind::ForLoop(fl) => {
            // The C-style `for` init declares a binding in the body's scope, so a
            // rewrite must reach it or its owning binding is never balanced. The
            // single init slot cannot host prepended siblings, so those go into the
            // loop-level `out`; the init itself is reinstalled last.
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
        HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => v.rewrite_block(b),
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
        HirStmtKind::Defer(deferred) => rewrite_deferred(v, deferred),

        // Re-emitted verbatim, no descent. Enumerated explicitly so a
        // new `HirStmtKind` forces a routing decision here rather than
        // being silently passed through a wildcard.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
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

/// Rewrite the statement of a `defer`, which becomes a block when the rewriter
/// emits anything beside it.
fn rewrite_deferred<V: HirStmtRewrite + ?Sized>(v: &mut V, deferred: &mut HirStmt) {
    let span = deferred.span;
    let empty = HirStmt::new(HirStmtKind::Block(HirBlock::new(Vec::new(), span)), span);
    let mut rewritten = Vec::with_capacity(1);
    v.rewrite_stmt(mem::replace(deferred, empty), &mut rewritten);

    *deferred = match rewritten.len() {
        1 => rewritten.remove(0),
        _ => HirStmt::new(HirStmtKind::Block(HirBlock::new(rewritten, span)), span),
    };
}

/// Invoke [`HirStmtRewrite::rewrite_block`] on every **value-position block**
/// reachable from `expr` — a `match` arm body `{ … }`, a `Block`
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

/// Default [`HirStmtRewrite::rewrite_match`]: the value-position blocks of a
/// `match`'s pattern bounds, scrutinee, guards and arm bodies, walked in place.
pub fn walk_match_value_blocks<V: HirStmtRewrite + ?Sized>(v: &mut V, m: &mut HirMatch) {
    rewrite_value_blocks(v, &mut m.scrutinee);
    for arm in &mut m.arms {
        rewrite_pattern_value_blocks(v, &mut arm.pattern);
        if let Some(guard) = arm.guard.as_mut() {
            rewrite_value_blocks(v, guard);
        }
        rewrite_value_blocks(v, &mut arm.body);
    }
}

/// The value-position blocks a pattern can host — the bounds of an
/// `IntRange`, the constant of a `ConstEq`, and every sub-pattern that holds
/// one. Exhaustive, so a pattern shape that grows an expression is routed here
/// rather than skipped.
pub fn rewrite_pattern_value_blocks<V: HirStmtRewrite + ?Sized>(
    v: &mut V,
    pattern: &mut HirPattern,
) {
    match pattern {
        HirPattern::IntRange { lo, hi, .. } => {
            rewrite_value_blocks(v, lo);
            rewrite_value_blocks(v, hi);
        }
        HirPattern::ConstEq { value, .. } => rewrite_value_blocks(v, value),
        HirPattern::Or(subs) => {
            for sub in subs {
                rewrite_pattern_value_blocks(v, sub);
            }
        }
        HirPattern::Struct { fields, .. } => {
            for (_, sub) in fields {
                rewrite_pattern_value_blocks(v, sub);
            }
        }
        HirPattern::Wildcard
        | HirPattern::Binding(_)
        | HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => {}
    }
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
        if let HirExprKind::Block(b) = &mut expr.kind {
            self.rewriter.rewrite_block(b);
            return;
        }

        // A `match` is a scope of its own: a pass that files cleanup per block
        // needs the arm bodies reached as blocks and the arm's bindings known
        // before each one. Same reason as the diversion above, one level up.
        if let HirExprKind::Match(m) = &mut expr.kind {
            self.rewriter.rewrite_match(m);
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

        // Remaining kinds carry no value-position block this pass cleans. A few
        // (`Synchronized.lock`, `ForOf.iterable`) could host one, but leaving them
        // only leaks a binding there — never a double-free. Enumerated, no wildcard.
        HirStmtKind::Return(None)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::LeaveTry(_)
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
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirExpr, HirExprKind};
    use crate::stmt::{HirForLoopStmt, HirIfStmt, HirWhileStmt};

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

    /// The literals of the block `defer deferred` holds once the marker has walked it.
    fn marked_in_defer(deferred: HirStmt) -> Vec<i128> {
        let defer_stmt = HirStmt::new(HirStmtKind::Defer(Box::new(deferred)), Span::dummy());
        let mut b = block(vec![defer_stmt]);
        Marker.rewrite_block(&mut b);
        assert_eq!(b.stmts.len(), 1, "nothing lands beside the `defer`");
        let HirStmtKind::Defer(deferred) = &b.stmts[0].kind else {
            panic!("the statement is still a `defer`");
        };
        let HirStmtKind::Block(body) = &deferred.kind else {
            panic!("the deferred statement is a block");
        };
        lit_values(body)
    }

    #[test]
    fn descends_into_the_block_of_a_defer() {
        let body = HirStmt::new(HirStmtKind::Block(block(vec![expr_stmt(7)])), Span::dummy());
        assert_eq!(marked_in_defer(body), vec![999, 7]);
    }

    /// A lone statement has no room for a sibling: the two become a block.
    #[test]
    fn a_lone_deferred_statement_becomes_a_block_with_its_sibling() {
        assert_eq!(marked_in_defer(expr_stmt(7)), vec![999, 7]);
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

    /// Marks every block carrying a value-position expression by prepending a
    /// statement to it — the shape a pass keyed on a *statement* needs, since it
    /// has nowhere else to put a sibling it must run before the value.
    struct ValuePositionMarker;
    impl HirStmtRewrite for ValuePositionMarker {
        fn rewrite_block_result(&mut self, block: &mut HirBlock) {
            if block.result.is_some() {
                block.stmts.push(expr_stmt(999));
            }
        }
    }

    /// A store spelled as the enclosing block's value (`{ data[i] = v }`) is not
    /// a statement, so a rewriter that inserts before such a store must be handed
    /// the value position — otherwise the insert is silently skipped and the
    /// element it was written for is leaked or under-counted.
    #[test]
    fn rewrite_reaches_the_block_value_position() {
        let mut b = HirBlock::new(vec![expr_stmt(1)], Span::dummy());
        b.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(50),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        )));
        ValuePositionMarker.rewrite_block(&mut b);
        assert_eq!(lit_values(&b), vec![1, 999]);
    }

    /// The value position of a *nested* block is reached too: the descent runs
    /// through `rewrite_stmt`, which routes a statement-position block back to
    /// `rewrite_block`.
    #[test]
    fn rewrite_reaches_a_nested_blocks_value_position() {
        let mut inner = HirBlock::new(vec![], Span::dummy());
        inner.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(51),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        )));
        let mut b = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Block(inner), Span::dummy())],
            Span::dummy(),
        );
        ValuePositionMarker.rewrite_block(&mut b);
        let HirStmtKind::Block(inner) = &b.stmts[0].kind else {
            panic!("expected the nested block to survive");
        };
        assert_eq!(lit_values(inner), vec![999]);
    }

    /// A block with no value expression gets no insert — the hook must not fire
    /// on a statement-only body.
    #[test]
    fn rewrite_skips_a_block_without_a_value() {
        let mut b = block(vec![expr_stmt(1)]);
        ValuePositionMarker.rewrite_block(&mut b);
        assert_eq!(lit_values(&b), vec![1]);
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
