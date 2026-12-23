//! Which statements and expressions can write memory that an earlier read of a
//! place might have observed — the one answer LICM's load hoist and CSE's
//! address-taken window both rest on.
//!
//! [`MemoryWriteFinder`] walks a statement, a block or an expression and stops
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
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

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

/// Finds the first node in a subtree whose own effect writes memory.
pub(crate) struct MemoryWriteFinder<'a> {
    /// Whether a given `Call` is known to write nothing. A pass with purity
    /// facts answers from them; one without answers `false` for every call.
    call_is_quiet: &'a dyn Fn(&HirExpr) -> bool,
    address_of: AddressOf,
    found: bool,
}

impl<'a> MemoryWriteFinder<'a> {
    /// A finder that has seen nothing yet.
    pub(crate) fn searching(
        call_is_quiet: &'a dyn Fn(&HirExpr) -> bool,
        address_of: AddressOf,
    ) -> Self {
        Self {
            call_is_quiet,
            address_of,
            found: false,
        }
    }

    /// Whether any statement of `block`, or its tail, writes memory.
    pub(crate) fn in_block(mut self, block: &HirBlock) -> bool {
        self.visit_block(block);
        self.found
    }

    /// Whether `stmt` or anything nested in it writes memory.
    pub(crate) fn in_stmt(mut self, stmt: &HirStmt) -> bool {
        self.visit_stmt(stmt);
        self.found
    }

    /// Whether `expr` or anything nested in it writes memory.
    pub(crate) fn in_expr(mut self, expr: &HirExpr) -> bool {
        self.visit_expr(expr);
        self.found
    }
}

impl HirVisit for MemoryWriteFinder<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        self.found = stmt_kind_writes_memory(&stmt.kind);
        if !self.found {
            walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        self.found = expr_kind_writes_memory(expr, self.call_is_quiet, self.address_of);
        if !self.found {
            walk_hir_expr(self, expr);
        }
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
/// creation, an async block. A reference-count decrement can run a destructor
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
        | HirExprKind::AsyncBlock(_)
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
