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
        ::axle_hir::HirStmtKind::Return(_)
            | ::axle_hir::HirStmtKind::If(_)
            | ::axle_hir::HirStmtKind::While(_)
            | ::axle_hir::HirStmtKind::DoWhile(_)
            | ::axle_hir::HirStmtKind::ForLoop(_)
            | ::axle_hir::HirStmtKind::ForOf(_)
            | ::axle_hir::HirStmtKind::Break
            | ::axle_hir::HirStmtKind::Continue
            | ::axle_hir::HirStmtKind::Throw(_)
            | ::axle_hir::HirStmtKind::TryCatch(_)
            | ::axle_hir::HirStmtKind::Synchronized(_)
            | ::axle_hir::HirStmtKind::Defer(_)
            | ::axle_hir::HirStmtKind::Free(_)
            | ::axle_hir::HirStmtKind::FreeArray { .. }
            | ::axle_hir::HirStmtKind::ReclaimSlot { .. }
            | ::axle_hir::HirStmtKind::StringFree(_)
            | ::axle_hir::HirStmtKind::MutexDestroy(_)
            | ::axle_hir::HirStmtKind::CloseStdlibHandle { .. }
            | ::axle_hir::HirStmtKind::CancelFutureHandle { .. }
            | ::axle_hir::HirStmtKind::StackDtor { .. }
            | ::axle_hir::HirStmtKind::DropOwnedObject { .. }
            | ::axle_hir::HirStmtKind::DropTraitObject { .. }
            | ::axle_hir::HirStmtKind::DropEnumPayload { .. }
            | ::axle_hir::HirStmtKind::DropArray { .. }
            | ::axle_hir::HirStmtKind::DropClosureEnv { .. }
            | ::axle_hir::HirStmtKind::SuperCall(_)
            | ::axle_hir::HirStmtKind::Block(_)
            | ::axle_hir::HirStmtKind::ArrayFill(_)
            | ::axle_hir::HirStmtKind::ArrayCopy(_)
            | ::axle_hir::HirStmtKind::ArrayMove(_)
            | ::axle_hir::HirStmtKind::NestedItem(_)
            | ::axle_hir::HirStmtKind::Error
    };
}

/// Every expression kind except `Field`, `SafeField`, `Call`, `Assign` and
/// `Compound`: the five the teardown walk reads a row from. `ArrayLen` is
/// listed because its row is guarded, so an `ArrayLen` of a non-candidate falls
/// through to the children.
macro_rules! expr_kinds_without_row {
    () => {
        ::axle_hir::HirExprKind::IntLiteral(_)
            | ::axle_hir::HirExprKind::FloatLiteral(_)
            | ::axle_hir::HirExprKind::BoolLiteral(_)
            | ::axle_hir::HirExprKind::CharLiteral(_)
            | ::axle_hir::HirExprKind::StringLiteral(_)
            | ::axle_hir::HirExprKind::NullLiteral
            | ::axle_hir::HirExprKind::Local(_)
            | ::axle_hir::HirExprKind::Param(_)
            | ::axle_hir::HirExprKind::Global(_)
            | ::axle_hir::HirExprKind::Index(_)
            | ::axle_hir::HirExprKind::ArrayLen(_)
            | ::axle_hir::HirExprKind::ScopedPath { .. }
            | ::axle_hir::HirExprKind::EnumCtor { .. }
            | ::axle_hir::HirExprKind::SelfExpr
            | ::axle_hir::HirExprKind::ArithBinary(_)
            | ::axle_hir::HirExprKind::CmpBinary(_)
            | ::axle_hir::HirExprKind::LogicBinary(_)
            | ::axle_hir::HirExprKind::BitBinary(_)
            | ::axle_hir::HirExprKind::RangeBinary(_)
            | ::axle_hir::HirExprKind::StringConcat { .. }
            | ::axle_hir::HirExprKind::Unary(_)
            | ::axle_hir::HirExprKind::StackAlloc(_)
            | ::axle_hir::HirExprKind::ArenaAlloc(_)
            | ::axle_hir::HirExprKind::HeapAlloc(_)
            | ::axle_hir::HirExprKind::SharedAlloc(_)
            | ::axle_hir::HirExprKind::NewArray(_)
            | ::axle_hir::HirExprKind::StructInit(_)
            | ::axle_hir::HirExprKind::ArrayInit(_)
            | ::axle_hir::HirExprKind::HeapArrayInit { .. }
            | ::axle_hir::HirExprKind::ArrayRepeat { .. }
            | ::axle_hir::HirExprKind::ArrayConcat { .. }
            | ::axle_hir::HirExprKind::TupleInit(_)
            | ::axle_hir::HirExprKind::TupleAccess { .. }
            | ::axle_hir::HirExprKind::Block(_)
            | ::axle_hir::HirExprKind::Ternary(_)
            | ::axle_hir::HirExprKind::Match(_)
            | ::axle_hir::HirExprKind::MatchType(_)
            | ::axle_hir::HirExprKind::NullCoalesce(_)
            | ::axle_hir::HirExprKind::IncDec(_)
            | ::axle_hir::HirExprKind::Deref(_)
            | ::axle_hir::HirExprKind::AddrOf(_)
            | ::axle_hir::HirExprKind::RefcountInc { .. }
            | ::axle_hir::HirExprKind::RefcountDec { .. }
            | ::axle_hir::HirExprKind::ShareOwned(_)
            | ::axle_hir::HirExprKind::TryUnwrapShared(_)
            | ::axle_hir::HirExprKind::Downgrade(_)
            | ::axle_hir::HirExprKind::UpgradeWeak(_)
            | ::axle_hir::HirExprKind::WeakDec(_)
            | ::axle_hir::HirExprKind::LayoutQuery(_)
            | ::axle_hir::HirExprKind::Cast(_)
            | ::axle_hir::HirExprKind::TypeCheck(_)
            | ::axle_hir::HirExprKind::Spawn(_)
            | ::axle_hir::HirExprKind::AsyncBlock(_)
            | ::axle_hir::HirExprKind::Await(_)
            | ::axle_hir::HirExprKind::HandleIsDone(_)
            | ::axle_hir::HirExprKind::HandleIsAlive(_)
            | ::axle_hir::HirExprKind::AwaitTimeout(_)
            | ::axle_hir::HirExprKind::CoroCreate(_)
            | ::axle_hir::HirExprKind::JoinCreate(_)
            | ::axle_hir::HirExprKind::Lambda(_)
            | ::axle_hir::HirExprKind::FnValue(_)
            | ::axle_hir::HirExprKind::Closure(_)
            | ::axle_hir::HirExprKind::EnvCapture(_)
            | ::axle_hir::HirExprKind::Prefetch(_)
            | ::axle_hir::HirExprKind::Error
    };
}

pub(super) use expr_kinds_without_row;
pub(super) use stmt_kinds_without_row;
