//! Structural control-flow queries over the HIR.
//!
//! Pure, side-effect-free recursion over `HirBlock` / `HirStmt` — no
//! types, no naming, no allocation. Shared so the two consumers cannot
//! drift:
//!
//! - `axle_sema::hir_checks::flow::reachable_return` (E0009 missing
//!   return) calls [`block_terminates`] with `tail_is_exit = true`: a
//!   block's tail expression is the function's implicit return value, so
//!   it counts as termination.
//! - `axle_sema::hir_passes::drop_insertion` calls [`stmt_terminates`]
//!   with `tail_is_exit = false`: there a tail expression is a
//!   fall-through *value* the dec-hoist still has to run before, so it is
//!   **not** an exit; only a `return` / `throw` / divergent infinite loop
//!   means control never reaches the scope-exit dec append point.
//!
//! `break` / `continue` are intentionally **not** treated as termination
//! here: they leave the enclosing loop, not the function. A caller that
//! needs "leaves the current block" (drop-insertion's per-block dec gate)
//! ORs a bare-`break`/`continue` check on top of [`stmt_terminates`].

use crate::expr::{ControlFlowRef, HirExpr, HirExprKind};
use crate::stmt::HirElseRef;
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

/// `true` when every path through `block` leaves the function via
/// `return` / `throw` (or a divergent infinite loop). When `tail_is_exit`
/// the block's tail expression (`block.result`) counts as an implicit
/// return; otherwise it is a fall-through value (see the module doc).
pub fn block_terminates(block: &HirBlock, tail_is_exit: bool) -> bool {
    let tail = tail_is_exit && block.result.is_some();
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return tail;
    }
    // Any top-level return / throw guarantees the block exits there.
    // Nested returns (inside `if` arms etc.) are handled recursively via
    // `stmt_terminates` on the last statement.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)))
    {
        return true;
    }
    stmts
        .last()
        .is_some_and(|s| stmt_terminates(s, tail_is_exit))
        || tail
}

/// `true` when `stmt`'s every path leaves the function via `return` /
/// `throw` (or a divergent infinite loop). `tail_is_exit` is threaded
/// into nested blocks (see [`block_terminates`]).
pub fn stmt_terminates(stmt: &HirStmt, tail_is_exit: bool) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Block(b) => block_terminates(b, tail_is_exit),
        HirStmtKind::If(i) => {
            let then_ok = block_terminates(&i.then_block, tail_is_exit);
            let else_ok = match i.else_branch() {
                Some(HirElseRef::Block(b)) => block_terminates(b, tail_is_exit),
                Some(HirElseRef::ElseIf(ei)) => stmt_terminates(ei, tail_is_exit),
                None => false,
            };
            then_ok && else_ok
        }
        // `try { … } catch { … } finally { … }` terminates when the
        // try-block AND every catch arm terminate, or when a `finally`
        // that itself terminates runs last on every path.
        HirStmtKind::TryCatch(tc) => {
            tc.finally_block
                .as_ref()
                .is_some_and(|b| block_terminates(b, tail_is_exit))
                || (block_terminates(&tc.try_block, tail_is_exit)
                    && tc
                        .catches
                        .iter()
                        .all(|c| block_terminates(&c.body, tail_is_exit)))
        }
        // Transparent wrappers: terminate iff their body does.
        HirStmtKind::TryResources(tr) => block_terminates(&tr.body, tail_is_exit),
        HirStmtKind::Synchronized(s) => block_terminates(&s.body, tail_is_exit),
        // `while (true) { … }` / `do { … } while (true)` / C-style
        // `for (init; ; update)` with no break reachable from the body's
        // top level never falls through — divergence, not fall-through.
        HirStmtKind::While(w) => {
            matches!(w.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&w.body)
        }
        HirStmtKind::DoWhile(dw) => {
            matches!(dw.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&dw.body)
        }
        HirStmtKind::ForLoop(fl) => fl.condition.is_none() && !body_can_break(&fl.body),
        // None of these leave the function on their own. A loop with a
        // normal exit condition can fall through (`ForOf` and a
        // conditional `While` / `ForLoop`), and `Break` / `Continue` leave
        // the loop, not the function. Enumerated explicitly (no wildcard)
        // so a new `HirStmtKind` forces a decision here.
        HirStmtKind::Expression(_)
        | HirStmtKind::VariableDecl(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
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
        | HirStmtKind::Error => false,
    }
}

/// `true` when evaluating `expr` never yields control back — every path through
/// it exits the function.
///
/// The question a **tail expression** raises. A block's trailing statement is
/// lifted into its `result` slot whatever it is, so a `match` written as the
/// last thing in a body arrives as the function's tail; when every arm returns,
/// it produces no value and none is owed. That is not the same as "its type is
/// `Unit`": a `match` with one diverging arm and one that yields is typed
/// `Unit` too, and it *does* have a value to hand back on the second arm.
/// Treating that one as a statement would drop the value silently, where
/// failing to route it is at least a build that stops.
///
/// Conservative towards `false`: an expression this cannot prove diverging is
/// reported as yielding, which keeps whatever the caller does for a real value.
pub fn expr_diverges(expr: &crate::HirExpr) -> bool {
    match &expr.kind {
        crate::HirExprKind::Match(m) => {
            !m.arms.is_empty() && m.arms.iter().all(|arm| expr_diverges(&arm.body))
        }
        crate::HirExprKind::Block(b) => block_terminates(b, false),
        // Enumerated with no wildcard, for the reason every classifier in this
        // file is: a new expression kind must be *classified* rather than fall
        // to `false`. The default direction is safe — an unproven expression is
        // reported as yielding — but a new diverging shape left here is a tail
        // that keeps trying to return a value it does not have.
        crate::HirExprKind::IntLiteral(_)
        | crate::HirExprKind::FloatLiteral(_)
        | crate::HirExprKind::BoolLiteral(_)
        | crate::HirExprKind::CharLiteral(_)
        | crate::HirExprKind::StringLiteral(_)
        | crate::HirExprKind::NullLiteral
        | crate::HirExprKind::Local(_)
        | crate::HirExprKind::Param(_)
        | crate::HirExprKind::Global(_)
        | crate::HirExprKind::Field(_)
        | crate::HirExprKind::SafeField(_)
        | crate::HirExprKind::Index(_)
        | crate::HirExprKind::ArrayLen(_)
        | crate::HirExprKind::ScopedPath { .. }
        | crate::HirExprKind::EnumCtor { .. }
        | crate::HirExprKind::SelfExpr
        | crate::HirExprKind::ArithBinary(_)
        | crate::HirExprKind::CmpBinary(_)
        | crate::HirExprKind::LogicBinary(_)
        | crate::HirExprKind::BitBinary(_)
        | crate::HirExprKind::RangeBinary(_)
        | crate::HirExprKind::StringConcat { .. }
        | crate::HirExprKind::Unary(_)
        | crate::HirExprKind::Call(_)
        | crate::HirExprKind::StackAlloc(_)
        | crate::HirExprKind::ArenaAlloc(_)
        | crate::HirExprKind::HeapAlloc(_)
        | crate::HirExprKind::SharedAlloc(_)
        | crate::HirExprKind::MallocArray(_)
        | crate::HirExprKind::StructInit(_)
        | crate::HirExprKind::ArrayInit(_)
        | crate::HirExprKind::HeapArrayInit { .. }
        | crate::HirExprKind::ArrayRepeat { .. }
        | crate::HirExprKind::ArrayConcat { .. }
        | crate::HirExprKind::TupleInit(_)
        | crate::HirExprKind::TupleAccess { .. }
        | crate::HirExprKind::Ternary(_)
        | crate::HirExprKind::MatchType(_)
        | crate::HirExprKind::NullCoalesce(_)
        | crate::HirExprKind::Assign(_)
        | crate::HirExprKind::Compound(_)
        | crate::HirExprKind::IncDec(_)
        | crate::HirExprKind::Deref(_)
        | crate::HirExprKind::AddrOf(_)
        | crate::HirExprKind::RefcountInc { .. }
        | crate::HirExprKind::RefcountDec { .. }
        | crate::HirExprKind::ShareOwned(_)
        | crate::HirExprKind::TryUnwrapShared(_)
        | crate::HirExprKind::Downgrade(_)
        | crate::HirExprKind::UpgradeWeak(_)
        | crate::HirExprKind::WeakDec(_)
        | crate::HirExprKind::LayoutQuery(_)
        | crate::HirExprKind::Cast(_)
        | crate::HirExprKind::TypeCheck(_)
        | crate::HirExprKind::Spawn(_)
        | crate::HirExprKind::AsyncBlock(_)
        | crate::HirExprKind::Await(_)
        | crate::HirExprKind::TaskIsAlive(_)
        | crate::HirExprKind::FutureIsDone(_)
        | crate::HirExprKind::AwaitTimeout(_)
        | crate::HirExprKind::CoroCreate(_)
        | crate::HirExprKind::JoinCreate(_)
        | crate::HirExprKind::Lambda(_)
        | crate::HirExprKind::FnValue(_)
        | crate::HirExprKind::Closure(_)
        | crate::HirExprKind::EnvCapture(_)
        | crate::HirExprKind::Prefetch(_)
        | crate::HirExprKind::Error => false,
    }
}

/// `true` when every path through `block` leaves the point that would
/// follow it — either by leaving the function (`return` / `throw` /
/// divergent loop, i.e. [`block_terminates`]) or by branching out of the
/// enclosing block via a terminal `break` / `continue`.
///
/// Definite-assignment uses this to decide which arms of a branch join
/// still reach the merge point: an arm that leaves the join cannot
/// constrain the merged assigned-set. Unlike [`body_can_break`] (which
/// finds a `break` *anywhere* in the block), this only fires when the
/// jump is in **terminal** position — code after a mid-block `break` still
/// reaches the join. The predicate is conservative: it claims "leaves"
/// only when it can prove control never falls through, so a dropped arm is
/// always genuinely divergent (never masking a real read-of-uninitialised).
pub fn arm_leaves_join(block: &HirBlock) -> bool {
    block_terminates(block, false) || block.stmts.last().is_some_and(stmt_leaves_via_jump)
}

/// `true` when `stmt`'s every path leaves the enclosing block before its
/// fall-through exit: it terminates the function ([`stmt_terminates`]) or
/// branches out via a terminal `break` / `continue`. The statement-level
/// counterpart of [`arm_leaves_join`], used for an `else if` arm.
pub fn stmt_leaves_join(stmt: &HirStmt) -> bool {
    stmt_terminates(stmt, false) || stmt_leaves_via_jump(stmt)
}

/// `true` when `stmt` unconditionally transfers control out of the
/// enclosing block via `break` / `continue` (to an enclosing loop) on
/// every path — the terminal-jump half of [`arm_leaves_join`].
/// (`return` / `throw` are the [`block_terminates`] half, handled by
/// [`arm_leaves_join`] directly, so they are `false` here.)
fn stmt_leaves_via_jump(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Break | HirStmtKind::Continue => true,
        // A nested block leaves iff its own tail leaves.
        HirStmtKind::Block(b) => arm_leaves_join(b),
        // An `if` leaves only when *every* arm leaves (then + else / else-if).
        HirStmtKind::If(i) => {
            arm_leaves_join(&i.then_block)
                && match i.else_branch() {
                    Some(HirElseRef::Block(b)) => arm_leaves_join(b),
                    Some(HirElseRef::ElseIf(ei)) => stmt_leaves_join(ei),
                    None => false,
                }
        }
        // Everything else does not unconditionally break/continue out of the
        // enclosing block. Enumerated explicitly (no wildcard) so a new
        // `HirStmtKind` forces a decision here, matching the sibling walks.
        HirStmtKind::Return(_)
        | HirStmtKind::Throw(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::VariableDecl(_)
        | HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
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
        | HirStmtKind::Error => false,
    }
}

/// `true` when `block` contains a `break` that targets the enclosing loop
/// (a nested loop swallows its own `break`). Drives the infinite-loop
/// divergence arms of [`stmt_terminates`].
fn body_can_break(block: &HirBlock) -> bool {
    body_can_break_impl(block, false)
}

/// `true` when `block` contains a `break` **or** `continue` that targets the
/// enclosing loop (a nested loop swallows its own). A do-while's first
/// iteration is guaranteed to run its body to the end **only** when neither can
/// fire — either jump can skip a tail statement (a `continue` jumps to the
/// condition test, a `break` out of the loop), so a definite-assignment pass
/// must not thread a do-while body's assignments straight through when this
/// holds.
pub fn body_can_break_or_continue(block: &HirBlock) -> bool {
    body_can_break_impl(block, true)
}

fn body_can_break_impl(block: &HirBlock, also_continue: bool) -> bool {
    // Descend the tail `result` expression too, not only the statements — a
    // `break` can sit in the block's trailing value position (`{ …; { break }
    // }`). Its sibling `block_terminates` already threads `block.result`;
    // dropping it here mis-classified a loop whose only `break` is in tail
    // position as divergent.
    block.stmts.iter().any(|s| stmt_can_break(s, also_continue))
        || block
            .result
            .as_deref()
            .is_some_and(|e| expr_can_break(e, also_continue))
}

fn stmt_can_break(stmt: &HirStmt, also_continue: bool) -> bool {
    match &stmt.kind {
        HirStmtKind::Break => true,
        HirStmtKind::Continue => also_continue,
        HirStmtKind::Block(b) => body_can_break_impl(b, also_continue),
        HirStmtKind::If(i) => {
            body_can_break_impl(&i.then_block, also_continue)
                || i.else_block()
                    .is_some_and(|b| body_can_break_impl(b, also_continue))
                || i.else_if()
                    .is_some_and(|s| stmt_can_break(s, also_continue))
        }
        HirStmtKind::TryCatch(tc) => {
            body_can_break_impl(&tc.try_block, also_continue)
                || tc
                    .catches
                    .iter()
                    .any(|c| body_can_break_impl(&c.body, also_continue))
                || tc
                    .finally_block
                    .as_ref()
                    .is_some_and(|b| body_can_break_impl(b, also_continue))
        }
        HirStmtKind::TryResources(tr) => body_can_break_impl(&tr.body, also_continue),
        HirStmtKind::Synchronized(s) => body_can_break_impl(&s.body, also_continue),
        HirStmtKind::Defer(inner) => stmt_can_break(inner, also_continue),
        // Statement-position expressions can carry a control-flow shape
        // whose own statements include a `Break` (`let _ = { break; 0 };`).
        HirStmtKind::Expression(e) => expr_can_break(e, also_continue),
        HirStmtKind::Return(Some(e)) => expr_can_break(e, also_continue),
        HirStmtKind::VariableDecl(v) => v
            .init
            .as_ref()
            .is_some_and(|e| expr_can_break(e, also_continue)),
        // Nested loops swallow their own `break` / `continue`.
        HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_) => false,
        // Cannot reach a `break` / `continue` that targets this loop.
        // Enumerated explicitly (no wildcard) so a new `HirStmtKind` forces a
        // decision here.
        HirStmtKind::Return(None)
        | HirStmtKind::Throw(_)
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
        | HirStmtKind::Error => false,
    }
}

/// `true` when `expr` carries a control-flow shape whose nested
/// statements contain a `break` reachable at the enclosing loop's nesting
/// level.
///
/// Variant selection is routed through [`HirExpr::as_control_flow`] — the
/// single closed classifier of "control flow in value position" — and the
/// resulting [`ControlFlowRef`] is matched exhaustively (no wildcard). A
/// non-control-flow expression yields `None` and categorically cannot hold
/// a statement-level `break`, so it is `false`. This shares the classifier
/// with [`ControlFlowRef::for_each_branch`] (the escape/arena value-out
/// walk): adding a new control-flow variant breaks *both* matches at
/// compile time, so neither can silently regrow a blind spot (e.g. a
/// walk that skips `NullCoalesce`).
///
/// The break-reachable positions are wider than the escape value-out set:
/// a `Block` descends into its statements (its tail is *not* a value-out
/// branch for escape, but a `break` can sit anywhere in its body), and a
/// `Match` arm's `guard` is searched as well as its `body`. These extra
/// positions are why this walk matches `ControlFlowRef` directly rather
/// than reusing `for_each_branch`.
fn expr_can_break(expr: &HirExpr, also_continue: bool) -> bool {
    let Some(cf) = expr.as_control_flow() else {
        return false;
    };
    let go = |e: &HirExpr| expr_can_break(e, also_continue);
    match cf {
        ControlFlowRef::Block(b) => body_can_break_impl(b, also_continue),
        ControlFlowRef::Ternary(c) => go(&c.then_expr) || go(&c.else_expr),
        ControlFlowRef::Match(m) => m.arms.iter().any(|a| {
            go(&a.body)
                || a.guard
                    .as_ref()
                    .is_some_and(|g| expr_can_break(g, also_continue))
        }),
        ControlFlowRef::NullCoalesce(nc) => go(&nc.lhs) || go(&nc.rhs),
        ControlFlowRef::MatchType(m) => m.arms.iter().any(|a| go(&a.body)),
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::LocalId;
    use crate::ids::TypeId;
    use crate::stmt::HirCatchClause;
    use crate::stmt::HirTryCatchStmt;
    use crate::stmt::HirWhileStmt;

    use super::*;
    use crate::expr::{
        HirConditional, HirExpr, HirExprKind, HirMatch, HirMatchArm, HirNullCoalesce,
    };
    use crate::ids::HirNodeId;
    use crate::pattern::HirPattern;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn break_stmt() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, Span::dummy())
    }

    fn return_stmt() -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(lit(0))), Span::dummy())
    }

    fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn catch_clause(body: HirBlock) -> HirCatchClause {
        HirCatchClause {
            exception_types: vec![HirType::User(TypeId::new(1))],
            variable: LocalId::new(0),
            variable_name: "e".into(),
            body,
            span: Span::dummy(),
            frame_field: None,
            binding_owned: false,
        }
    }

    fn try_catch(
        try_block: HirBlock,
        catches: Vec<HirCatchClause>,
        finally_block: Option<HirBlock>,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block,
                catches,
                finally_block,
            }),
            Span::dummy(),
        )
    }

    fn continue_stmt() -> HirStmt {
        HirStmt::new(HirStmtKind::Continue, Span::dummy())
    }

    /// A block whose tail statement is a `continue` leaves the join (it
    /// jumps to the enclosing loop head, never reaching the code after).
    #[test]
    fn test_arm_leaves_join_tail_continue_is_true() {
        assert!(arm_leaves_join(&block_of(vec![continue_stmt()])));
    }

    /// A block whose tail statement is a `break` leaves the join.
    #[test]
    fn test_arm_leaves_join_tail_break_is_true() {
        assert!(arm_leaves_join(&block_of(vec![break_stmt()])));
    }

    /// A block that returns leaves the join (function exit).
    #[test]
    fn test_arm_leaves_join_return_is_true() {
        assert!(arm_leaves_join(&block_of(vec![return_stmt()])));
    }

    /// A straight-line block that falls through does NOT leave the join —
    /// it reaches the merge point and must constrain it.
    #[test]
    fn test_arm_leaves_join_plain_block_is_false() {
        let e = HirStmt::new(HirStmtKind::Expression(lit(0)), Span::dummy());
        assert!(!arm_leaves_join(&block_of(vec![e])));
    }

    /// A `break` that is not in terminal position (code follows it) does
    /// not make the arm leave the join — the trailing code still reaches
    /// the merge, so the conservative answer is `false`.
    #[test]
    fn test_arm_leaves_join_non_terminal_break_is_false() {
        let after = HirStmt::new(HirStmtKind::Expression(lit(0)), Span::dummy());
        assert!(!arm_leaves_join(&block_of(vec![break_stmt(), after])));
    }

    /// A bare `return;` statement terminates.
    #[test]
    fn test_stmt_terminates_return_is_true() {
        assert!(stmt_terminates(&return_stmt(), false));
    }

    /// A plain expression statement does not terminate.
    #[test]
    fn test_stmt_terminates_expression_is_false() {
        let e = HirStmt::new(HirStmtKind::Expression(lit(0)), Span::dummy());
        assert!(!stmt_terminates(&e, false));
    }

    /// `try { return } catch { return }` with no finally: terminates iff
    /// the try AND every catch terminate — here both do.
    #[test]
    fn test_stmt_terminates_try_and_all_catches_return_is_true() {
        let tc = try_catch(
            block_of(vec![return_stmt()]),
            vec![catch_clause(block_of(vec![return_stmt()]))],
            None,
        );
        assert!(stmt_terminates(&tc, false));
    }

    /// `try { return } catch { /* falls through */ }` with no finally:
    /// the catch does not terminate, so the try-catch does not.
    #[test]
    fn test_stmt_terminates_try_returns_one_catch_falls_through_is_false() {
        let tc = try_catch(
            block_of(vec![return_stmt()]),
            vec![catch_clause(block_of(vec![]))],
            None,
        );
        assert!(!stmt_terminates(&tc, false));
    }

    /// A `finally` that itself terminates makes the whole try-catch
    /// terminate regardless of the try / catch outcome — the finally runs
    /// last on every path.
    #[test]
    fn test_stmt_terminates_finally_returns_is_true() {
        let tc = try_catch(
            block_of(vec![]),
            vec![catch_clause(block_of(vec![]))],
            Some(block_of(vec![return_stmt()])),
        );
        assert!(stmt_terminates(&tc, false));
    }

    /// A try-catch where neither the try, the catch, nor a (missing)
    /// finally terminates does not terminate.
    #[test]
    fn test_stmt_terminates_try_catch_none_terminate_is_false() {
        let tc = try_catch(block_of(vec![]), vec![catch_clause(block_of(vec![]))], None);
        assert!(!stmt_terminates(&tc, false));
    }

    /// `while (true) { }` with no reachable `break` diverges — counts as
    /// termination (control never falls through).
    #[test]
    fn test_stmt_terminates_infinite_while_no_break_is_true() {
        let w = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: wrap(HirExprKind::BoolLiteral(true)),
                body: block_of(vec![]),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(stmt_terminates(&w, false));
    }

    /// `while (true) { break; }` can fall through via the break, so it
    /// does NOT terminate.
    #[test]
    fn test_stmt_terminates_infinite_while_with_break_is_false() {
        let w = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: wrap(HirExprKind::BoolLiteral(true)),
                body: block_of(vec![break_stmt()]),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(!stmt_terminates(&w, false));
    }

    /// REGRESSION (block.result blind spot): a `break` reachable only through
    /// the loop body's TAIL result expression (`while (true) { { break; } }`
    /// where the inner block is the body's `result`, not a statement) must be
    /// seen by `body_can_break` — its sibling `block_terminates` already
    /// threads `block.result`. Missing it mis-classifies the loop as divergent
    /// (E0009 suppressed, post-loop drop decs mis-placed → fall off returning
    /// undef).
    #[test]
    fn test_body_can_break_through_tail_result_expression() {
        let break_in_result = wrap(HirExprKind::Block(Box::new(block_of(vec![break_stmt()]))));
        let body = HirBlock::with_result(vec![], break_in_result, Span::dummy());
        assert!(
            body_can_break(&body),
            "a break in the block's tail result expression must be seen"
        );
    }

    /// End-to-end: `while (true)` whose body reaches `break` only via its tail
    /// result is NOT divergent — it can fall through, so it does not terminate.
    #[test]
    fn test_stmt_terminates_infinite_while_with_tail_result_break_is_false() {
        let break_in_result = wrap(HirExprKind::Block(Box::new(block_of(vec![break_stmt()]))));
        let w = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: wrap(HirExprKind::BoolLiteral(true)),
                body: HirBlock::with_result(vec![], break_in_result, Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(
            !stmt_terminates(&w, false),
            "a while(true) that can break via its tail result is not divergent"
        );
    }

    /// `block_terminates` with `tail_is_exit = true` counts a tail
    /// expression as the implicit return; with `false` it does not.
    #[test]
    fn test_block_terminates_tail_expr_depends_on_tail_is_exit() {
        let block = HirBlock::with_result(vec![], lit(0), Span::dummy());
        assert!(block_terminates(&block, true));
        assert!(!block_terminates(&block, false));
    }

    /// A block-expression whose body contains a `break` at top level.
    fn block_with_break() -> HirExpr {
        let block = HirBlock::new(vec![break_stmt()], Span::dummy());
        wrap(HirExprKind::Block(Box::new(block)))
    }

    fn conditional(then_e: HirExpr, else_e: HirExpr) -> HirConditional {
        HirConditional {
            cond: Box::new(lit(1)),
            then_expr: Box::new(then_e),
            else_expr: Box::new(else_e),
        }
    }

    #[test]
    fn test_expr_can_break_plain_literal_is_false() {
        assert!(!expr_can_break(&lit(0), false));
    }

    #[test]
    fn test_expr_can_break_block_with_break_is_true() {
        assert!(expr_can_break(&block_with_break(), false));
    }

    #[test]
    fn test_expr_can_break_block_without_break_is_false() {
        let block = HirBlock::new(vec![], Span::dummy());
        assert!(!expr_can_break(
            &wrap(HirExprKind::Block(Box::new(block))),
            false
        ));
    }

    #[test]
    fn test_expr_can_break_ternary_then_branch_is_true() {
        let t = conditional(block_with_break(), lit(0));
        assert!(expr_can_break(&wrap(HirExprKind::Ternary(t)), false));
    }

    #[test]
    fn test_expr_can_break_ternary_else_branch_is_true() {
        let c = conditional(lit(0), block_with_break());
        assert!(expr_can_break(&wrap(HirExprKind::Ternary(c)), false));
    }

    #[test]
    fn test_expr_can_break_conditional_cond_only_is_false() {
        // The `cond` is evaluated unconditionally and is never reported as
        // a break-bearing branch — only `then` / `else` are searched.
        let c = HirConditional {
            cond: Box::new(block_with_break()),
            then_expr: Box::new(lit(0)),
            else_expr: Box::new(lit(0)),
        };
        assert!(!expr_can_break(&wrap(HirExprKind::Ternary(c)), false));
    }

    #[test]
    fn test_expr_can_break_match_arm_body_is_true() {
        let m = HirMatch {
            scrutinee: Box::new(lit(0)),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body: block_with_break(),
                span: Span::dummy(),
            }],
        };
        assert!(expr_can_break(&wrap(HirExprKind::Match(m)), false));
    }

    #[test]
    fn test_expr_can_break_match_arm_guard_is_true() {
        let m = HirMatch {
            scrutinee: Box::new(lit(0)),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: Some(block_with_break()),
                body: lit(0),
                span: Span::dummy(),
            }],
        };
        assert!(expr_can_break(&wrap(HirExprKind::Match(m)), false));
    }

    // A `break` inside either `??` operand must be seen: `NullCoalesce`
    // routes through the shared control-flow classifier, so neither
    // operand is skipped.
    #[test]
    fn test_expr_can_break_null_coalesce_lhs_is_true() {
        let nc = HirNullCoalesce {
            lhs: Box::new(block_with_break()),
            rhs: Box::new(lit(0)),
            branchless: false,
        };
        assert!(expr_can_break(&wrap(HirExprKind::NullCoalesce(nc)), false));
    }

    #[test]
    fn test_expr_can_break_null_coalesce_rhs_is_true() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(0)),
            rhs: Box::new(block_with_break()),
            branchless: false,
        };
        assert!(expr_can_break(&wrap(HirExprKind::NullCoalesce(nc)), false));
    }

    #[test]
    fn test_expr_can_break_null_coalesce_no_break_is_false() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(1)),
            rhs: Box::new(lit(2)),
            branchless: false,
        };
        assert!(!expr_can_break(&wrap(HirExprKind::NullCoalesce(nc)), false));
    }

    // Integration through `body_can_break` — the bridge a `while (true)`
    // divergence check uses: a statement-position `??` carrying a `break`
    // in one operand must surface up the statement walk — the
    // statement-level counterpart of the `expr_can_break` check above.
    #[test]
    fn test_body_can_break_through_null_coalesce_expression_stmt_is_true() {
        let nc = HirNullCoalesce {
            lhs: Box::new(block_with_break()),
            rhs: Box::new(lit(0)),
            branchless: false,
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(wrap(HirExprKind::NullCoalesce(nc))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        assert!(body_can_break(&body));
    }

    // Counterpart negative case: a statement-position `??` with no break in
    // either operand does not surface a break.
    #[test]
    fn test_body_can_break_through_null_coalesce_no_break_is_false() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(1)),
            rhs: Box::new(lit(2)),
            branchless: false,
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(wrap(HirExprKind::NullCoalesce(nc))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        assert!(!body_can_break(&body));
    }
}
