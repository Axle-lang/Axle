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

use std::mem;

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::naming::async_await_temp_name;
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    visitor, HirArraySegment, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind,
    HirVariableDecl, LocalId, NodeBuilder, NodeIdAllocator,
};

use crate::hir_passes::async_lowering::synth;
use crate::hir_passes::LocalMinter;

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
    // The minter seeds its checked id counter once (O(1) per fresh temp) and
    // buffers the `__awN` temporaries; they append onto `f.locals` after the
    // walk, so no live-table rescan happens per mint.
    let mut h = Hoister {
        ids,
        minter: LocalMinter::for_function(f),
    };
    h.rewrite_block(&mut f.body);
    h.minter.commit_to(f);
}

struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
    /// Detached `__awN` minter (checked `LocalId` bump + buffer) — drained
    /// onto `f.locals` after the walk, so a hoist run stays O(n) in temps.
    minter: LocalMinter,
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
        visitor::walk_block_rewrite(self, block);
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
            let await_expr = mem::replace(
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
        self.minter
            .fresh(|id| async_await_temp_name(id.0), ty.clone(), span)
    }
}

/// Mutable children of an expression, for the hoist descent. The
/// pass hoists awaits only out of the **eager** operand positions —
/// the ones evaluated unconditionally before the host expression — so
/// those are the arms that return children. Lazily-evaluated operands
/// stay inline (hoisting would change evaluation order / run a future
/// unconditionally); leaves and the remaining value forms carry no
/// await-hoisting site here.
///
/// Every `HirExprKind` is enumerated (no `_`): a new await-bearing
/// variant must break this match's compilation rather than have its
/// awaits silently escape the hoist (CONV-003/028 applied to the
/// async normaliser).
fn child_exprs_mut(e: &mut HirExpr) -> Vec<&mut HirExpr> {
    match &mut e.kind {
        // The address is an ordinary child expression.
        HirExprKind::Prefetch(inner) => vec![inner],
        // Eager operands — descend so a nested await is hoisted ahead
        // of the host expression.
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
        HirExprKind::HeapArrayInit { elements, .. } => elements.iter_mut().collect(),
        HirExprKind::ArrayConcat { segments, .. } => segments
            .iter_mut()
            .map(|seg| match seg {
                HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
            })
            .collect(),
        HirExprKind::StructInit(s) => s.fields.iter_mut().map(|f| &mut f.value).collect(),
        HirExprKind::TaskIsAlive(t) => vec![t],
        // `.timeout(ms)` itself stays inline (it is not segmented — see
        // `async_check`'s loop/protected gates), but a nested `await` in
        // its future or deadline must still be hoisted ahead of it.
        HirExprKind::AwaitTimeout(at) => vec![&mut at.future, &mut at.millis],

        // Lazy / short-circuit operands — an await on a conditionally
        // evaluated side must stay in place: hoisting it would run the
        // future unconditionally and change evaluation. Codegen lowers
        // it inline (driving the loop where the branch reaches it),
        // which preserves the short-circuit. An await nested in such an
        // operand inside a loop / protected scope is still caught by
        // `async_check` (it walks every child expression). `Ternary`
        // staying inline is locked by
        // `test_async_lowering_await_in_ternary_stays_inline`.
        HirExprKind::LogicBinary(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_) => Vec::new(),

        // Leaves — no sub-expression to descend into.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => Vec::new(),

        // Remaining value forms — not await-hoisting sites here. The
        // compiler-synthesised memory / refcount / ownership-transfer
        // nodes (`drop_insertion` runs before this pass) wrap a place,
        // not a user operand; the allocation forms, `EnumCtor`,
        // `RangeBinary`, `Compound`, `IncDec`, `Deref`, `AddrOf`,
        // `TypeCheck` and value-`Block` are not hoisted; and the
        // concurrency nodes are owned by the suspension machinery, not
        // operand hoisting (`Await` itself is peeled in `hoist_in_expr`
        // before this function is reached).
        HirExprKind::EnumCtor { .. }
        | HirExprKind::RangeBinary(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::FutureIsDone(_)
        | HirExprKind::CoroCreate(_)
        // The futures buffer is a fresh `ArrayConcat`/array-literal built from
        // plain `Future<T>`-returning calls — no await can occur inside it —
        // so, like `CoroCreate`, it is opaque to the hoist descent.
        | HirExprKind::JoinCreate(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{ArithOp, HirArithBinary, HirConditional, HirNodeId, HirType, ScalarSignedness};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn leaf() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    #[test]
    fn test_child_exprs_mut_eager_binary_descends_both_operands() {
        // An arithmetic binary evaluates both operands unconditionally, so
        // a nested await in either must be hoisted ahead of it.
        let mut e = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(leaf()),
                rhs: Box::new(leaf()),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::default(),
                exactness: Default::default(),
            }),
        );
        assert_eq!(
            child_exprs_mut(&mut e).len(),
            2,
            "both eager operands are exposed as hoist sites"
        );
    }

    #[test]
    fn test_child_exprs_mut_lazy_ternary_yields_no_hoist_site() {
        // A ternary evaluates only the taken branch; hoisting a branch await
        // would run the future unconditionally and change evaluation order.
        let mut e = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(leaf()),
                then_expr: Box::new(leaf()),
                else_expr: Box::new(leaf()),
            }),
        );
        assert!(
            child_exprs_mut(&mut e).is_empty(),
            "a lazily-evaluated ternary exposes no operand to hoisting"
        );
    }

    #[test]
    fn test_child_exprs_mut_leaf_has_no_children() {
        let mut e = leaf();
        assert!(
            child_exprs_mut(&mut e).is_empty(),
            "a leaf carries no sub-expression to descend into"
        );
    }
}
