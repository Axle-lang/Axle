//! Which statements and expressions can write memory that an earlier read of a
//! place might have observed — the one answer LICM's load hoist and CSE's
//! address-taken window both rest on.
//!
//! [`MemoryWrites`] walks a statement, a block or an expression and stops
//! at the first node whose own effect is a write. Both classifiers
//! ([`stmt_kind_writes_memory`], [`expr_kind_writes_memory`]) name every variant,
//! so a node kind added to the HIR is classified here before anything compiles.
//!
//! Which way "conservative" runs: a false *writes* costs a missed hoist or a
//! missed merge; a false *no write* reads a stale value. Every case that cannot
//! be proven quiet therefore answers *writes*. The only quiet ones are a node
//! whose effect is confined to a local binding, to fresh storage nobody else has
//! a name for yet, or to a reference-count header no readable expression names.
//!
//! Entry: any HIR. Exit: a verdict; the walk mutates nothing.

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::query::Probe;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

/// Whether taking an address is itself counted as a write.
///
/// A loop hoist counts it: an `&x` lets code the walk never sees store through
/// the pointer on a later iteration. A straight-line window does not: it sees the
/// store that follows and tracks address-taken bindings separately.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddressOf {
    CountsAsWrite,
    Ignored,
}

/// What decides whether a subtree writes memory.
pub(crate) struct MemoryWrites<'a> {
    /// Whether a given `Call` is known to write nothing. A pass with purity
    /// facts answers from them; one without answers `false` for every call.
    pub(crate) call_is_quiet: &'a dyn Fn(&HirExpr) -> bool,
    pub(crate) address_of: AddressOf,
}

impl MemoryWrites<'_> {
    fn at_stmt(&self, stmt: &HirStmt) -> Probe {
        Probe::found_when(stmt_kind_writes_memory(&stmt.kind))
    }

    fn at_expr(&self, expr: &HirExpr) -> Probe {
        Probe::found_when(expr_kind_writes_memory(
            expr,
            self.call_is_quiet,
            self.address_of,
        ))
    }

    /// Whether any statement of `block`, or its tail, writes memory.
    pub(crate) fn in_block(&self, block: &HirBlock) -> bool {
        block.any_node(|s| self.at_stmt(s), |e| self.at_expr(e))
    }

    /// Whether `stmt` or anything nested in it writes memory.
    pub(crate) fn in_stmt(&self, stmt: &HirStmt) -> bool {
        stmt.any_node(|s| self.at_stmt(s), |e| self.at_expr(e))
    }

    /// Whether `expr` or anything nested in it writes memory.
    pub(crate) fn in_expr(&self, expr: &HirExpr) -> bool {
        expr.any_node(|s| self.at_stmt(s), |e| self.at_expr(e))
    }
}

/// Whether the store target is a place another expression can read back.
/// A local or parameter binding is tracked by the binding-write analyses
/// instead; an invalid target is refused as a write.
fn is_place(target: &HirLValue) -> bool {
    match target {
        HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => true,
        HirLValue::Error => true,
        HirLValue::Local(_) | HirLValue::Param(_) => false,
    }
}

/// Whether the statement *itself* writes memory. Its children are the walk's
/// business: a statement that only sequences or branches answers `false` here and
/// the writes inside it are found when the walk reaches them.
///
/// The bulk statements (`ArrayFill`, `ArrayCopy`, `ArrayMove`) store through
/// their destination without an `Assign` the expression walk could see. Every
/// compiler-inserted release frees storage or runs a destructor, either of which
/// writes. `Synchronized` is an acquire: a load hoisted out of it would be read
/// before the lock orders it.
pub(crate) fn stmt_kind_writes_memory(kind: &HirStmtKind) -> bool {
    match kind {
        HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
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
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Error => true,
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::If(_)
        | HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::LeaveTry(_)
        | HirStmtKind::NestedItem(_) => false,
    }
}

/// Whether the expression *itself* writes memory; its operands are the walk's
/// business.
///
/// A store through a place, an allocation (its constructor runs arbitrary code)
/// and a call not proven quiet write. So does anything that hands control to
/// code the walk cannot see: an `await`, a `spawn`, a coroutine or join
/// creation. A reference-count decrement can run a destructor
/// and free; an increment only moves a header word that no `Field`, `Index` or
/// `Deref` names, so it is quiet. Construction of a value into fresh storage is
/// quiet: no earlier read could have seen that storage.
pub(crate) fn expr_kind_writes_memory(
    expr: &HirExpr,
    call_is_quiet: &dyn Fn(&HirExpr) -> bool,
    address_of: AddressOf,
) -> bool {
    match &expr.kind {
        HirExprKind::Assign(a) => is_place(&a.target),
        HirExprKind::Compound(c) => is_place(&c.target),
        HirExprKind::IncDec(d) => is_place(&d.target),
        HirExprKind::Call(_) => !call_is_quiet(expr),
        HirExprKind::AddrOf(_) => address_of == AddressOf::CountsAsWrite,
        HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::WeakDec(_)
        | HirExprKind::Await(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Error => true,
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
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Deref(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_) => false,
    }
}
