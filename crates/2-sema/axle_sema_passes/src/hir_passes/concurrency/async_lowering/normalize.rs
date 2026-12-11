//! Await normalisation — hoist each eager-position `await` to its own statement.
//!
//! After this pass an async body's eager awaits read
//!
//! ```text
//! let __awN : T = await <future-expr>;
//! ```
//!
//! and every use site reads `__awN`. Lazy operands (ternary, `match`,
//! `&&`/`||`/`??`) and the positions this walk does not descend (an
//! assignment target's index or receiver, a `Compound` value, a block
//! expression, a `spawn` operand) keep their await inline; codegen lowers those
//! shapes, and the samples under `tests/samples/compile_pass/concurrency/` pin
//! them.

use std::mem;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::async_await_temp_name;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor;
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};

use crate::hir_passes::concurrency::async_lowering::synth;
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
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        // The body builder parks a block's trailing expression in
        // `block.result`. In statement position — the only blocks this rewriter
        // descends into — that value is discarded, so materialise it as a
        // statement for the segmenter and frame rewrite, which walk `stmts`
        // alone. Block-expressions keep their result.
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
                    self.hoist_keeping_top_await(init, out);
                }
            }
            HirStmtKind::Expression(e) => match &mut e.kind {
                HirExprKind::Assign(asg) => self.hoist_keeping_top_await(&mut asg.value, out),
                _ => self.hoist_keeping_top_await(e, out),
            },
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
    /// [`Self::hoist_in_expr`] for the position of a statement's value, where
    /// `let r = await fut;`, `x = await fut;` and a bare `await fut;` are already
    /// the normal form: only awaits nested INSIDE the future are hoisted.
    fn hoist_keeping_top_await(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        match &mut e.kind {
            HirExprKind::Await(a) => self.hoist_in_expr(&mut a.future, out),
            _ => self.hoist_in_expr(e, out),
        }
    }

    /// Replace every `Await` inside `e` (depth-first, left-to-right)
    /// with a fresh `Local(__awN)` read, pushing the hoisted
    /// `let __awN = await <fut>;` onto `out`.
    fn hoist_in_expr(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        if let HirExprKind::Await(a) = &mut e.kind {
            // The awaited future expression may itself contain
            // awaits (`await f(await g())`) — hoist those first so
            // their declarations land before this one.
            self.hoist_in_expr(&mut a.future, out);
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

    fn fresh_local(&mut self, ty: &HirType, span: Span) -> LocalId {
        self.minter
            .fresh(|id| async_await_temp_name(id.0), ty.clone(), span)
    }
}

/// Mutable children of an expression, for the hoist descent. The
/// pass hoists awaits only out of the **eager** operand positions —
/// the ones evaluated unconditionally before the host expression — so
/// those are the arms that return children. Lazily-evaluated operands
/// stay inline (hoisting would change evaluation order / run a future
/// unconditionally); leaves carry no sub-expression.
///
/// Every [`HirExprKind`] is enumerated (no `_`): a new await-bearing variant
/// must break this match's compilation rather than have its awaits silently
/// escape the hoist (CONV-003/028 applied to the async normaliser).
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

        // `.timeout(ms)` itself stays inline (it is not segmented — see
        // `async_check`'s loop/protected gates), but a nested `await` in
        // its future or deadline must still be hoisted ahead of it.
        HirExprKind::AwaitTimeout(at) => vec![&mut at.future, &mut at.millis],

        // Lazy / short-circuit operands keep an await in place: hoisting would
        // run the future unconditionally and change evaluation, while codegen
        // lowers it inline and preserves the short-circuit. An await nested in a
        // loop is still caught by `async_check`, which walks every child; the
        // test locks `Ternary`.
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

        // Not await-hoisting sites: the synthesised memory / refcount nodes wrap
        // a place, not a user operand; the allocation forms and the value forms
        // are not hoisted; and the concurrency nodes belong to the suspension
        // machinery (`Await` itself is peeled before this function is reached).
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
        | HirExprKind::NewArray(_)
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::CoroCreate(_)

        // The futures buffer is a fresh `ArrayConcat`/array-literal built from
        // plain `Future<T>`-returning calls — no await can occur inside it —
        // so, like `CoroCreate`, it is opaque to the hoist descent.
        | HirExprKind::JoinCreate(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::{ArithOp, LogicOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirAwait, HirCallExpr, HirCallTarget, HirConditional,
        HirLValue, HirLogicBinary,
    };
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirThrowStmt};

    use super::*;

    const CALLER: u32 = 9;
    const FIRST_CALLEE: u32 = 1;
    const SECOND_CALLEE: u32 = 2;
    const SENTINEL: i128 = 7;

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

    fn int_expr(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn bool_expr(value: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(value),
        )
    }

    /// A call to function `fid` with `args`, typed `ty`.
    fn call_expr(fid: u32, args: Vec<HirExpr>, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(fid)),
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `g()` typed as the `Future<i32>` an `await` consumes.
    fn future_call(fid: u32) -> HirExpr {
        call_expr(fid, Vec::new(), HirType::Future(Box::new(HirType::I32)))
    }

    fn await_of(future: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(future),
                unwind: Default::default(),
            }),
        )
    }

    fn expr_stmt(expr: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr), sp())
    }

    /// An async function whose body is `stmts`.
    fn async_fn_with(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// Run the normaliser alone; the counter starts clear of the fixture's ids.
    fn normalize_body(f: &mut HirFunction) {
        run(f, &mut NodeIdAllocator::new(1000));
    }

    /// The function a `__aw` temporary's awaited call names, when `stmt` is one.
    fn hoisted_callee(stmt: &HirStmt) -> Option<FunctionId> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return None;
        };
        let HirExprKind::Await(awaited) = &decl.init.as_ref()?.kind else {
            return None;
        };
        let HirExprKind::Call(call) = &awaited.future.kind else {
            return None;
        };
        match call.target {
            HirCallTarget::Function(fid) => Some(fid),
            _ => None,
        }
    }

    /// A tail expression is an implicit return: it becomes the body's last
    /// statement, so every exit the segmenter sees is a `return`.
    #[test]
    fn test_normalize_tail_expression_becomes_a_trailing_return() {
        let mut f = async_fn_with(Vec::new());
        f.body = HirBlock::with_result(Vec::new(), int_expr(SENTINEL), sp());
        normalize_body(&mut f);
        assert!(
            f.body.result.is_none(),
            "the tail is moved out of the block value"
        );
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
        assert!(matches!(f.body.stmts[0].kind, HirStmtKind::Return(Some(_))));
    }

    /// A nested block keeps its tail as a statement too: the segmenter walks
    /// `stmts` alone, so a block value parked in `result` would be dropped.
    #[test]
    fn test_normalize_nested_block_tail_becomes_an_expression_statement() {
        let nested = HirBlock::with_result(Vec::new(), int_expr(SENTINEL), sp());
        let mut f = async_fn_with(vec![HirStmt::new(HirStmtKind::Block(nested), sp())]);
        normalize_body(&mut f);
        let HirStmtKind::Block(block) = &f.body.stmts[0].kind else {
            panic!("the nested block stays a block");
        };
        assert!(block.result.is_none(), "the nested tail is materialised");
        assert_eq!(block.stmts.len(), 1, "{:?}", block.stmts);
        assert!(matches!(block.stmts[0].kind, HirStmtKind::Expression(_)));
    }

    /// An await in a call's argument is hoisted into its own declaration ahead
    /// of the statement, and the call reads the temporary.
    #[test]
    fn test_normalize_await_in_a_call_argument_is_hoisted_ahead_of_the_call() {
        let call = call_expr(
            CALLER,
            vec![await_of(future_call(FIRST_CALLEE))],
            HirType::I32,
        );
        let mut f = async_fn_with(vec![expr_stmt(call)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        let HirStmtKind::Expression(e) = &f.body.stmts[1].kind else {
            panic!("the call statement stays");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("the statement is still the call");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::Local(_)),
            "the call reads the temporary"
        );
    }

    /// Two awaits in one call are hoisted in argument order: the first
    /// argument's suspension is the first one the machine takes.
    #[test]
    fn test_normalize_two_awaits_in_one_call_hoist_in_argument_order() {
        let call = call_expr(
            CALLER,
            vec![
                await_of(future_call(FIRST_CALLEE)),
                await_of(future_call(SECOND_CALLEE)),
            ],
            HirType::I32,
        );
        let mut f = async_fn_with(vec![expr_stmt(call)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 3, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        assert!(matches!(
            hoisted_callee(&f.body.stmts[1]),
            Some(fid) if fid == FunctionId::new(SECOND_CALLEE)
        ));
    }

    /// The right operand of `&&` runs only when the left one holds, so its await
    /// is not hoisted above the short-circuit.
    #[test]
    fn test_normalize_await_in_a_logic_right_operand_stays_inline() {
        let logic = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(bool_expr(true)),
                rhs: Box::new(await_of(future_call(FIRST_CALLEE))),
            }),
        );
        let mut f = async_fn_with(vec![expr_stmt(logic)]);
        normalize_body(&mut f);
        assert_eq!(
            f.body.stmts.len(),
            1,
            "no temporary is declared for the guarded operand"
        );
        let HirStmtKind::Expression(e) = &f.body.stmts[0].kind else {
            panic!("the statement stays");
        };
        let HirExprKind::LogicBinary(logic) = &e.kind else {
            panic!("the logic node stays");
        };
        assert!(
            matches!(logic.rhs.kind, HirExprKind::Await(_)),
            "the operand keeps its await"
        );
    }

    /// A conditional evaluates one branch, so an await in a branch is not
    /// hoisted above the choice.
    #[test]
    fn test_normalize_await_in_a_ternary_branch_stays_inline() {
        let ternary = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(bool_expr(true)),
                then_expr: Box::new(await_of(future_call(FIRST_CALLEE))),
                else_expr: Box::new(int_expr(0)),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(ternary),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let mut f = async_fn_with(vec![decl]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
    }

    /// A returned await is hoisted, and the return reads the temporary.
    #[test]
    fn test_normalize_returned_await_is_hoisted_and_the_return_reads_it() {
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(await_of(future_call(FIRST_CALLEE)))),
            sp(),
        );
        let mut f = async_fn_with(vec![ret]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        let HirStmtKind::Return(Some(value)) = &f.body.stmts[1].kind else {
            panic!("the return stays");
        };
        assert!(matches!(value.kind, HirExprKind::Local(_)));
    }

    /// `x = await g(await h())`: the inner await is hoisted, while the assignment
    /// keeps the outer await as its value, so the store still follows the resume.
    #[test]
    fn test_normalize_assignment_await_keeps_its_value_and_hoists_only_the_inner() {
        let outer = await_of(call_expr(
            FIRST_CALLEE,
            vec![await_of(future_call(SECOND_CALLEE))],
            HirType::Future(Box::new(HirType::I32)),
        ));
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(outer),
            }),
        );
        let mut f = async_fn_with(vec![expr_stmt(assign)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(SECOND_CALLEE)
        ));
        let HirStmtKind::Expression(e) = &f.body.stmts[1].kind else {
            panic!("the assignment stays");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("the assignment stays");
        };
        assert!(
            matches!(a.value.kind, HirExprKind::Await(_)),
            "the outer await remains the assigned value"
        );
    }

    /// `let r = await g();` is already the normal form: the declaration keeps its
    /// own await, and only awaits nested inside its future are hoisted.
    #[test]
    fn test_normalize_declaration_await_is_kept_as_the_normal_form() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(await_of(future_call(FIRST_CALLEE))),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let mut f = async_fn_with(vec![decl]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
        let HirStmtKind::VariableDecl(d) = &f.body.stmts[0].kind else {
            panic!("the declaration stays");
        };
        assert!(matches!(
            d.init.as_ref().map(|init| &init.kind),
            Some(HirExprKind::Await(_))
        ));
    }

    /// An await inside an assignment target is not hoisted: the target is not one
    /// of the eager positions the descent walks, so it stays where codegen lowers it.
    #[test]
    fn test_normalize_await_in_an_assignment_target_stays_inline() {
        let target = HirLValue::Field {
            receiver: Box::new(await_of(future_call(FIRST_CALLEE))),
            index: 0,
            origin: TypeId::new(CALLER),
            bytes: Default::default(),
        };
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(int_expr(1)),
            }),
        );
        let mut f = async_fn_with(vec![expr_stmt(assign)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
    }

    /// An `if` condition's await is hoisted above the `if`, so the branch tests
    /// the temporary.
    #[test]
    fn test_normalize_if_condition_await_is_hoisted_above_the_branch() {
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: await_of(future_call(FIRST_CALLEE)),
                then_block: HirBlock::new(Vec::new(), sp()),
                else_arm: None,
            }),
            sp(),
        );
        let mut f = async_fn_with(vec![branch]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        let HirStmtKind::If(ifs) = &f.body.stmts[1].kind else {
            panic!("the if stays");
        };
        assert!(matches!(ifs.condition.kind, HirExprKind::Local(_)));
    }

    /// A `throw` operand's await is hoisted ahead of the throw.
    #[test]
    fn test_normalize_throw_operand_await_is_hoisted_ahead_of_the_throw() {
        let thrown = call_expr(
            CALLER,
            vec![await_of(future_call(FIRST_CALLEE))],
            HirType::I32,
        );
        let throw = HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: thrown,
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        );
        let mut f = async_fn_with(vec![throw]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        assert!(matches!(f.body.stmts[1].kind, HirStmtKind::Throw(_)));
    }
}
