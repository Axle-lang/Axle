//! The HIR kinds a hand-rolled appearance walk has no row for, written once.
//!
//! The teardown walk ([`super::elem_disqualifier`]) and the reclaim walk
//! ([`super::reclaim_proof`]) clear a handful of statement and expression
//! shapes and step into the children of every other. Naming those other kinds
//! in an or-pattern, rather than a `_` arm, makes a new HIR variant a compile
//! error here until someone decides whether it owns a row.
//!
//! Entry: a `match` over `HirStmtKind` or `HirExprKind` whose earlier arms take
//! the kinds with a row. Exit: an or-pattern covering every kind those arms do
//! not take unguarded.

/// Every statement kind except `Expression` and `VariableDecl`: the two a walk
/// always reads a row from. `Free` is listed because its rows are guarded, so a
/// `Free` no guard takes falls through to the children.
macro_rules! stmt_kinds_without_row {
    () => {
        ::axle_hir::stmt::HirStmtKind::Return(_)
            | ::axle_hir::stmt::HirStmtKind::If(_)
            | ::axle_hir::stmt::HirStmtKind::While(_)
            | ::axle_hir::stmt::HirStmtKind::DoWhile(_)
            | ::axle_hir::stmt::HirStmtKind::ForLoop(_)
            | ::axle_hir::stmt::HirStmtKind::ForOf(_)
            | ::axle_hir::stmt::HirStmtKind::Break
            | ::axle_hir::stmt::HirStmtKind::Continue
            | ::axle_hir::stmt::HirStmtKind::Throw(_)
            | ::axle_hir::stmt::HirStmtKind::TryCatch(_)
            | ::axle_hir::stmt::HirStmtKind::Synchronized(_)
            | ::axle_hir::stmt::HirStmtKind::Defer(_)
            | ::axle_hir::stmt::HirStmtKind::Free(_)
            | ::axle_hir::stmt::HirStmtKind::FreeArray { .. }
            | ::axle_hir::stmt::HirStmtKind::ReclaimSlot { .. }
            | ::axle_hir::stmt::HirStmtKind::StringFree(_)
            | ::axle_hir::stmt::HirStmtKind::MutexDestroy(_)
            | ::axle_hir::stmt::HirStmtKind::CloseStdlibHandle { .. }
            | ::axle_hir::stmt::HirStmtKind::CancelFutureHandle { .. }
            | ::axle_hir::stmt::HirStmtKind::StackDtor { .. }
            | ::axle_hir::stmt::HirStmtKind::DropOwnedObject { .. }
            | ::axle_hir::stmt::HirStmtKind::DropTraitObject { .. }
            | ::axle_hir::stmt::HirStmtKind::DropEnumPayload { .. }
            | ::axle_hir::stmt::HirStmtKind::DropArray { .. }
            | ::axle_hir::stmt::HirStmtKind::DropClosureEnv { .. }
            | ::axle_hir::stmt::HirStmtKind::SuperCall(_)
            | ::axle_hir::stmt::HirStmtKind::Block(_)
            | ::axle_hir::stmt::HirStmtKind::LeaveTry(_)
            | ::axle_hir::stmt::HirStmtKind::ArrayFill(_)
            | ::axle_hir::stmt::HirStmtKind::ArrayCopy(_)
            | ::axle_hir::stmt::HirStmtKind::ArrayMove(_)
            | ::axle_hir::stmt::HirStmtKind::NestedItem(_)
            | ::axle_hir::stmt::HirStmtKind::Error
    };
}

/// Every expression kind except `Field`, `SafeField`, `Call`, `Assign` and
/// `Compound`: the five the teardown walk reads a row from. `ArrayLen` is
/// listed because its row is guarded, so an `ArrayLen` of a non-candidate falls
/// through to the children.
macro_rules! expr_kinds_without_row {
    () => {
        ::axle_hir::expr::HirExprKind::IntLiteral(_)
            | ::axle_hir::expr::HirExprKind::FloatLiteral(_)
            | ::axle_hir::expr::HirExprKind::BoolLiteral(_)
            | ::axle_hir::expr::HirExprKind::CharLiteral(_)
            | ::axle_hir::expr::HirExprKind::StringLiteral(_)
            | ::axle_hir::expr::HirExprKind::NullLiteral
            | ::axle_hir::expr::HirExprKind::Local(_)
            | ::axle_hir::expr::HirExprKind::Param(_)
            | ::axle_hir::expr::HirExprKind::Global(_)
            | ::axle_hir::expr::HirExprKind::Index(_)
            | ::axle_hir::expr::HirExprKind::ArrayLen(_)
            | ::axle_hir::expr::HirExprKind::ScopedPath { .. }
            | ::axle_hir::expr::HirExprKind::EnumCtor { .. }
            | ::axle_hir::expr::HirExprKind::SelfExpr
            | ::axle_hir::expr::HirExprKind::ArithBinary(_)
            | ::axle_hir::expr::HirExprKind::CmpBinary(_)
            | ::axle_hir::expr::HirExprKind::LogicBinary(_)
            | ::axle_hir::expr::HirExprKind::BitBinary(_)
            | ::axle_hir::expr::HirExprKind::RangeBinary(_)
            | ::axle_hir::expr::HirExprKind::StringConcat { .. }
            | ::axle_hir::expr::HirExprKind::Unary(_)
            | ::axle_hir::expr::HirExprKind::StackAlloc(_)
            | ::axle_hir::expr::HirExprKind::ArenaAlloc(_)
            | ::axle_hir::expr::HirExprKind::HeapAlloc(_)
            | ::axle_hir::expr::HirExprKind::SharedAlloc(_)
            | ::axle_hir::expr::HirExprKind::NewArray(_)
            | ::axle_hir::expr::HirExprKind::StructInit(_)
            | ::axle_hir::expr::HirExprKind::ArrayInit(_)
            | ::axle_hir::expr::HirExprKind::HeapArrayInit { .. }
            | ::axle_hir::expr::HirExprKind::ArrayRepeat { .. }
            | ::axle_hir::expr::HirExprKind::ArrayConcat { .. }
            | ::axle_hir::expr::HirExprKind::TupleInit(_)
            | ::axle_hir::expr::HirExprKind::TupleAccess { .. }
            | ::axle_hir::expr::HirExprKind::Block(_)
            | ::axle_hir::expr::HirExprKind::Ternary(_)
            | ::axle_hir::expr::HirExprKind::Match(_)
            | ::axle_hir::expr::HirExprKind::MatchType(_)
            | ::axle_hir::expr::HirExprKind::NullCoalesce(_)
            | ::axle_hir::expr::HirExprKind::IncDec(_)
            | ::axle_hir::expr::HirExprKind::Deref(_)
            | ::axle_hir::expr::HirExprKind::AddrOf(_)
            | ::axle_hir::expr::HirExprKind::RefcountInc { .. }
            | ::axle_hir::expr::HirExprKind::RefcountDec { .. }
            | ::axle_hir::expr::HirExprKind::ShareOwned(_)
            | ::axle_hir::expr::HirExprKind::TryUnwrapShared(_)
            | ::axle_hir::expr::HirExprKind::Downgrade(_)
            | ::axle_hir::expr::HirExprKind::UpgradeWeak(_)
            | ::axle_hir::expr::HirExprKind::WeakDec(_)
            | ::axle_hir::expr::HirExprKind::LayoutQuery(_)
            | ::axle_hir::expr::HirExprKind::Cast(_)
            | ::axle_hir::expr::HirExprKind::TypeCheck(_)
            | ::axle_hir::expr::HirExprKind::Spawn(_)
            | ::axle_hir::expr::HirExprKind::AsyncBlock(_)
            | ::axle_hir::expr::HirExprKind::Await(_)
            | ::axle_hir::expr::HirExprKind::HandleIsDone(_)
            | ::axle_hir::expr::HirExprKind::HandleIsAlive(_)
            | ::axle_hir::expr::HirExprKind::AwaitTimeout(_)
            | ::axle_hir::expr::HirExprKind::CoroCreate(_)
            | ::axle_hir::expr::HirExprKind::JoinCreate(_)
            | ::axle_hir::expr::HirExprKind::FnValue(_)
            | ::axle_hir::expr::HirExprKind::Closure(_)
            | ::axle_hir::expr::HirExprKind::EnvCapture(_)
            | ::axle_hir::expr::HirExprKind::Prefetch(_)
            | ::axle_hir::expr::HirExprKind::Error
    };
}

pub(super) use expr_kinds_without_row;
pub(super) use stmt_kinds_without_row;
