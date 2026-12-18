//! How a function body touches its candidate array tables.
//!
//! A table is **sealed** when the only way the program can read or change a cell
//! is through the table's own name: `t[i]`, `t[i] = v`, `t.length`, and the
//! release the compiler plants at the end of its life. The check is a count, not
//! a catalogue of bad uses: every occurrence of the table's local anywhere in the
//! body is tallied, and every occurrence that sits in one of those four sanctioned
//! positions is tallied again. Sealed means the two counts agree — so a use this
//! module has never heard of (a call argument, a cast to a raw pointer, a spread,
//! a `for-of` source, a whole-array assignment, a `memcpy` idiom, a vector
//! builtin's buffer) is an occurrence nobody sanctioned and unseals the table by
//! construction.
//!
//! Two kinds of use cannot be seen as an occurrence of the local and are named
//! instead: a closure capture (read through `visit_capture_source`)
//! and the address of an element (`&t[i]`, where the local sits in an otherwise
//! sanctioned position). Code this pass cannot see into — a lambda that was never
//! hoisted — unseals every table of the function.
//!
//! Exit invariant: `TableUses::sealed` answers `true` only for a table whose
//! every write is among `TableUses::stored_intervals`.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use super::unbound::interval_under;
use crate::hir_analyses::range::env::{env_set, Env};
use crate::hir_analyses::range::loop_exec::induction_seed;
use crate::hir_analyses::range::RangeCtx;

/// What one expression node does to a table.
enum Use<'a> {
    /// `t[i]` or `t.length`: reads a cell or the count.
    Access(LocalId),
    /// `t[i] = value`: the one write whose value is known.
    Store { table: LocalId, value: &'a HirExpr },
    /// `t[i] op= v` or `t[i]++`: a write whose value depends on the old cell.
    Update(LocalId),
    /// `&t[i]`: a pointer into the cells, through which anything can be written.
    Address(LocalId),
    /// A lambda body this pass cannot read.
    Opaque,
    /// Nothing a table cares about.
    Neutral,
}

/// The tally of a body's uses of a set of candidate tables.
pub(super) struct TableUses<'c> {
    ctx: &'c RangeCtx,
    candidates: &'c HashSet<LocalId>,
    occurrences: HashMap<LocalId, u64>,
    sanctioned: HashMap<LocalId, u64>,
    unsealed: HashSet<LocalId>,
    opaque_code: bool,
    stored: HashMap<LocalId, Vec<Interval>>,
    self_referential: HashSet<LocalId>,
    /// The `for v of lo..hi` counters the visit is inside, each at its range:
    /// a value stored from one of them is bounded by it.
    counters: Env,
}

impl<'c> TableUses<'c> {
    /// Tally every use of a candidate in `body`, evaluating each stored value
    /// as it is met: the visitor lends a node only for the call, so the value
    /// cannot be kept for later.
    pub(super) fn scan(
        ctx: &'c RangeCtx,
        body: &HirBlock,
        candidates: &'c HashSet<LocalId>,
    ) -> Self {
        let mut uses = TableUses {
            ctx,
            candidates,
            occurrences: HashMap::new(),
            sanctioned: HashMap::new(),
            unsealed: HashSet::new(),
            opaque_code: false,
            stored: HashMap::new(),
            self_referential: HashSet::new(),
            counters: Env::new(),
        };
        uses.visit_block(body);
        uses
    }

    /// Whether some store into `id` computes its value from a cell of `id`
    /// itself — the shape only an inductive hypothesis can bound.
    pub(super) fn self_referential(&self, id: LocalId) -> bool {
        self.self_referential.contains(&id)
    }

    /// Whether `id` is reachable only through its own name, so that
    /// [`Self::stored_intervals`] lists everything written into it.
    pub(super) fn sealed(&self, id: LocalId) -> bool {
        !self.opaque_code
            && !self.unsealed.contains(&id)
            && self.occurrences.get(&id) == self.sanctioned.get(&id)
    }

    /// The interval of the value stored into `id`'s cells at each store site.
    pub(super) fn stored_intervals(&self, id: LocalId) -> &[Interval] {
        match self.stored.get(&id) {
            Some(intervals) => intervals.as_slice(),
            None => &[],
        }
    }

    fn occur(&mut self, id: LocalId) {
        if self.candidates.contains(&id) {
            let count = self.occurrences.entry(id).or_default();
            *count = count.saturating_add(1);
        }
    }

    fn sanction(&mut self, id: LocalId) {
        if self.candidates.contains(&id) {
            let count = self.sanctioned.entry(id).or_default();
            *count = count.saturating_add(1);
        }
    }

    fn record_store(&mut self, table: LocalId, value: &HirExpr) {
        if self.candidates.contains(&table) {
            let interval = interval_under(self.ctx, &self.counters, value);
            self.stored.entry(table).or_default().push(interval);
            if reads_cell_of(value, table) {
                self.self_referential.insert(table);
            }
        }
    }

    fn apply(&mut self, usage: Use<'_>) {
        match usage {
            Use::Access(table) => self.sanction(table),
            Use::Store { table, value } => {
                self.sanction(table);
                self.record_store(table, value);
            }
            Use::Update(table) | Use::Address(table) => {
                self.unsealed.insert(table);
            }
            Use::Opaque => self.opaque_code = true,
            Use::Neutral => {}
        }
    }
}

impl HirVisit for TableUses<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(table) = released_table(&stmt.kind) {
            self.sanction(table);
        }
        let HirStmtKind::ForOf(for_of) = &stmt.kind else {
            walk_hir_stmt(self, stmt);
            return;
        };
        let outer = self.counters.clone();
        let written = for_of.body.binding_writes().locals;
        let seed = induction_seed(
            self.ctx,
            &outer,
            &for_of.pattern,
            &for_of.iterable,
            &written,
        );
        if let Some((counter, range)) = seed {
            env_set(&mut self.counters, self.ctx, counter, range);
        }
        walk_hir_stmt(self, stmt);
        self.counters = outer;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            self.occur(*id);
        }
        self.apply(classify(&expr.kind));
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Local(id) = lvalue {
            self.occur(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            self.unsealed.insert(*id);
        }
    }
}

/// Whether `value` reads a cell of `table` anywhere inside it.
fn reads_cell_of(value: &HirExpr, table: LocalId) -> bool {
    let mut finder = CellReader {
        table,
        found: false,
    };
    finder.visit_expr(value);
    finder.found
}

struct CellReader {
    table: LocalId,
    found: bool,
}

impl HirVisit for CellReader {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if element_read(expr) == Some(self.table) {
            self.found = true;
        }
        walk_hir_expr(self, expr);
    }
}

/// The local `expr` is, when it is nothing but that local.
fn bare_local(expr: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Local(id) = expr.kind {
        Some(id)
    } else {
        None
    }
}

/// The table an lvalue writes a cell of.
fn element_target(target: &HirLValue) -> Option<LocalId> {
    match target {
        HirLValue::Index { receiver, .. } => bare_local(receiver),
        HirLValue::Local(_)
        | HirLValue::Param(_)
        | HirLValue::Field { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
    }
}

/// The table a `t[i]` expression reads a cell of.
fn element_read(expr: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Index(i) = &expr.kind {
        bare_local(&i.receiver)
    } else {
        None
    }
}

/// The table a release statement frees, when it frees the local itself. A
/// release ends the table's life and reads no cell.
fn released_table(kind: &HirStmtKind) -> Option<LocalId> {
    let operand = match kind {
        HirStmtKind::Free(operand)
        | HirStmtKind::FreeArray { ptr: operand, .. }
        | HirStmtKind::DropArray { ptr: operand, .. }
        | HirStmtKind::DropOwnedObject { ptr: operand, .. }
        | HirStmtKind::DropTraitObject { ptr: operand, .. } => operand,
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
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => return None,
    };
    bare_local(operand)
}

/// Classify one expression node. Exhaustive on purpose: a variant added to the
/// HIR must be decided here, because a node that can write a cell and is filed
/// under "neutral" by default is a wrong bound.
fn classify(kind: &HirExprKind) -> Use<'_> {
    match kind {
        HirExprKind::Index(i) => bare_local(&i.receiver).map_or(Use::Neutral, Use::Access),
        HirExprKind::ArrayLen(l) => bare_local(&l.receiver).map_or(Use::Neutral, Use::Access),
        HirExprKind::Assign(a) => {
            element_target(&a.target).map_or(Use::Neutral, |table| Use::Store {
                table,
                value: &a.value,
            })
        }
        HirExprKind::Compound(c) => element_target(&c.target).map_or(Use::Neutral, Use::Update),
        HirExprKind::IncDec(d) => element_target(&d.target).map_or(Use::Neutral, Use::Update),
        HirExprKind::AddrOf(inner) => element_read(inner).map_or(Use::Neutral, Use::Address),
        HirExprKind::Lambda(_) => Use::Opaque,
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
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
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
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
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
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => Use::Neutral,
    }
}
