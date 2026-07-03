//! Await normalisation — hoist every `await` to its own statement.
//!
//! After this pass the ONLY await shape in an async body is
//!
//! ```text
//! let __awN : T = await <future-expr>;
//! ```
//!
//! and every original use site reads `__awN` instead. The segmenter
//! then has exactly one suspension shape to split on. Hoisting moves
//! the await's evaluation before the rest of its host expression —
//! the documented MVP evaluation-order trade for `g() + await f`
//! shapes.

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::naming::async_await_temp_name;
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::NodeBuilder;
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLocal, HirStmt, HirStmtKind, HirVariableDecl, LocalId,
    NodeIdAllocator,
};

use crate::hir_passes::async_lowering::synth;
use crate::hir_passes::next_local_id;
use axle_common::id_alloc::IdAllocator;

/// Hoist every await in `f`'s body into its own declaration
/// statement, registering the `__awN` temporaries in `f.locals`.
pub(super) fn run(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    // A tail-expression body result is an implicit return — make it
    // explicit so the segmenter and the DONE-store rewrite see every
    // exit as a `Return` statement.
    if let Some(result) = f.body.result.take() {
        let span = result.span;
        f.body
            .stmts
            .push(HirStmt::new(HirStmtKind::Return(Some(*result)), span));
    }
    // Seed the local-id counter once (O(1) per fresh temp), not by
    // rescanning `locals` for the max on every mint (O(n²) across a hoist
    // run that pushes many temporaries).
    let next_local = IdAllocator::new(next_local_id(&f.locals));
    let mut h = Hoister {
        ids,
        locals: &mut f.locals,
        next_local,
    };
    h.rewrite_block(&mut f.body);
}

struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
    locals: &'a mut Vec<HirLocal>,
    /// Checked running `LocalId` minter — `fresh_local` bumps it once per
    /// temp, so a hoist run stays O(n) in the number of temps.
    next_local: IdAllocator<LocalId>,
}

impl NodeBuilder for Hoister<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for Hoister<'_> {
    fn rewrite_block(&mut self, block: &mut axle_hir::HirBlock) {
        // The body builder parks a block's trailing expression in
        // `block.result`. In *statement* position (if/loop/bare-block
        // bodies — the only blocks this rewriter descends into) that
        // value is discarded, so materialise it as a statement; the
        // segmenter and the frame rewrite only walk `stmts`.
        // Block-EXPRESSIONS keep their result: the statement walker
        // never reaches them.
        if let Some(result) = block.result.take() {
            let span = result.span;
            block
                .stmts
                .push(HirStmt::new(HirStmtKind::Expression(*result), span));
        }
        axle_hir::visitor::walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Hoist awaits out of this statement's expressions FIRST so
        // the prepended declarations land before it; then descend
        // into nested blocks via the default walker.
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = d.init.as_mut() {
                    // `let r = await fut;` is already the normal form —
                    // hoist only awaits nested INSIDE the future expr.
                    if let HirExprKind::Await(a) = &mut init.kind {
                        self.hoist_in_expr(&mut a.future, out);
                    } else {
                        self.hoist_in_expr(init, out);
                    }
                }
            }
            HirStmtKind::Expression(e) => {
                // Bare `await fut;` and `x = await fut;` are normal
                // forms too.
                match &mut e.kind {
                    HirExprKind::Await(a) => self.hoist_in_expr(&mut a.future, out),
                    HirExprKind::Assign(asg) => {
                        if let HirExprKind::Await(a) = &mut asg.value.kind {
                            self.hoist_in_expr(&mut a.future, out);
                        } else {
                            self.hoist_in_expr(&mut asg.value, out);
                        }
                    }
                    _ => self.hoist_in_expr(e, out),
                }
            }
            HirStmtKind::Return(Some(e)) => {
                self.hoist_in_expr(e, out);
            }
            HirStmtKind::If(i) => self.hoist_in_expr(&mut i.condition, out),
            HirStmtKind::Throw(t) => self.hoist_in_expr(&mut t.value, out),
            // Loop heads cannot host awaits (async_check rejects
            // awaits anywhere inside loops) and the remaining kinds
            // carry no user expression that could contain one.
            _ => {}
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

impl Hoister<'_> {
    /// Replace every `Await` inside `e` (depth-first, left-to-right)
    /// with a fresh `Local(__awN)` read, pushing the hoisted
    /// `let __awN = await <fut>;` onto `out`.
    fn hoist_in_expr(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        if let HirExprKind::Await(_) = &e.kind {
            // The awaited future expression may itself contain
            // awaits (`await f(await g())`) — hoist those first so
            // their declarations land before this one.
            if let HirExprKind::Await(a) = &mut e.kind {
                self.hoist_in_expr(&mut a.future, out);
            }
            let span = synth(e.span);
            let local = self.fresh_local(&e.ty, span);
            let await_expr = std::mem::replace(
                e,
                self.build_expr(span, e.ty.clone(), HirExprKind::Local(local)),
            );
            out.push(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local,
                    name: async_await_temp_name(local.0),
                    ty: await_expr.ty.clone(),
                    init: Some(await_expr),
                    mutability: Mutability::Mutable,
                }),
                span,
            ));
            return;
        }
        for child in child_exprs_mut(e) {
            self.hoist_in_expr(child, out);
        }
    }

    fn fresh_local(&mut self, ty: &axle_hir::HirType, span: Span) -> LocalId {
        let id = self.next_local.fresh();
        self.locals.push(HirLocal {
            id,
            name: async_await_temp_name(id.0),
            ty: ty.clone(),
            span,
            ..HirLocal::default()
        });
        id
    }
}

/// Mutable children of an expression, for the hoist descent. Only
/// the shapes that can host an await in a valid async body matter;
/// everything else returns no children (their sub-shapes are either
/// impossible here or rejected upstream by `async_check`).
fn child_exprs_mut(e: &mut HirExpr) -> Vec<&mut HirExpr> {
    match &mut e.kind {
        HirExprKind::ArithBinary(b) => vec![&mut b.lhs, &mut b.rhs],
        HirExprKind::CmpBinary(b) => vec![&mut b.lhs, &mut b.rhs],
        HirExprKind::BitBinary(b) => vec![&mut b.lhs, &mut b.rhs],
        HirExprKind::Unary(u) => vec![&mut u.operand],
        HirExprKind::Cast(c) => vec![&mut c.expr],
        HirExprKind::Call(c) => c.args.iter_mut().collect(),
        HirExprKind::StringConcat { parts } => parts.iter_mut().collect(),
        HirExprKind::Assign(a) => vec![&mut a.value],
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => vec![&mut f.receiver],
        HirExprKind::Index(i) => vec![&mut i.receiver, &mut i.idx],
        HirExprKind::TupleAccess { base, .. } => vec![base],
        HirExprKind::TupleInit(els) | HirExprKind::ArrayInit(els) => els.iter_mut().collect(),
        HirExprKind::StructInit(s) => s.fields.iter_mut().map(|f| &mut f.value).collect(),
        HirExprKind::TaskIsAlive(t) => vec![t],
        // `.timeout(ms)` itself stays inline (it is not segmented — see
        // `async_check`'s loop/protected gates), but a nested `await` in
        // its future or deadline must still be hoisted ahead of it.
        HirExprKind::AwaitTimeout(at) => vec![&mut at.future, &mut at.millis],
        // Logical / coalesce operands short-circuit: an await on the lazy
        // side would change evaluation if hoisted, so leave it in place —
        // codegen lowers it inline (driving the loop where the branch
        // reaches it), which preserves the short-circuit. An await nested
        // in such an operand inside a loop / protected scope is still
        // caught by `async_check` (it walks every child expression).
        _ => Vec::new(),
    }
}
