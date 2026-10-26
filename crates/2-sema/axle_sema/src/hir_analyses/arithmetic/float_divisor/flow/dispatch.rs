//! The exhaustive dispatch of [`FlowWalk`]: which statement and expression kinds
//! have walk rules of their own, and which only descend.
//!
//! Every variant is named, so a new HIR node has to say here whether it writes a
//! binding, runs conditionally or runs at a time the walk cannot place.

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{ArithOp, HirExpr, HirExprKind, HirStmt, HirStmtKind};

use super::{written_in_block, written_in_stmt, FlowWalk, Slot};

impl HirVisit for FlowWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => self.declare(decl),
            HirStmtKind::If(branch) => self.branch(branch),
            HirStmtKind::While(looped) => self.while_loop(stmt, looped),
            HirStmtKind::DoWhile(looped) => self.do_while(stmt, looped),
            HirStmtKind::ForLoop(looped) => self.for_loop(looped),
            HirStmtKind::ForOf(looped) => self.for_of(stmt, looped),
            HirStmtKind::TryCatch(attempt) => self.attempt(stmt, attempt),
            HirStmtKind::Defer(inner) => {
                self.isolated(written_in_stmt(inner), |walk| walk.visit_stmt(inner));
            }
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::Synchronized(_)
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
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::ArithBinary(arith) => {
                // Operands first: the divisor is read after the dividend ran.
                walk_hir_expr(self, expr);
                let is_float_division =
                    matches!(arith.op, ArithOp::Div | ArithOp::Mod) && expr.ty.is_float();
                if is_float_division
                    && expr.id.is_table_keyable()
                    && self.divisor_is_proven(expr, &arith.rhs)
                {
                    self.proven.insert(expr.id);
                }
            }
            HirExprKind::Assign(assign) => {
                walk_hir_expr(self, expr);
                if let Some(slot) = Slot::of_lvalue(&assign.target) {
                    self.store(slot, Some(assign.value.as_ref()), &expr.ty);
                }
            }
            HirExprKind::Compound(compound) => {
                walk_hir_expr(self, expr);
                if let Some(slot) = Slot::of_lvalue(&compound.target) {
                    self.store(slot, None, &expr.ty);
                }
            }
            HirExprKind::IncDec(step) => {
                walk_hir_expr(self, expr);
                if let Some(slot) = Slot::of_lvalue(&step.target) {
                    self.store(slot, None, &expr.ty);
                }
            }
            HirExprKind::Ternary(cond) => self.ternary(cond),
            HirExprKind::LogicBinary(logic) => self.short_circuit(logic),
            HirExprKind::NullCoalesce(coalesce) => {
                self.visit_expr(&coalesce.lhs);
                self.optionally(|walk| walk.visit_expr(&coalesce.rhs));
            }
            HirExprKind::Match(matched) => {
                self.visit_expr(&matched.scrutinee);
                self.alternatives(&matched.arms, |walk, arm| walk.visit_match_arm(arm));
            }
            HirExprKind::MatchType(matched) => {
                self.alternatives(&matched.arms, |walk, arm| walk.visit_expr(&arm.body));
            }
            HirExprKind::AsyncBlock(block) => {
                self.isolated(written_in_block(block), |walk| walk.visit_block(block));
            }
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::CmpBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => walk_hir_expr(self, expr),
        }
    }
}
