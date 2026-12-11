//! The consumer-side proof: which handles of one function are followed to a
//! launch proven to hand its value over.
//!
//! An `await` holds a handle, and a handle says nothing about the launch
//! behind it. This follows one through the function's locals — those every
//! write of which is such a launch — and answers no for a handle that came
//! from anywhere else.
//!
//! Entry: one function body, read-only. Exit: [`AwaitedValues`], which owns
//! what it computed and borrows nothing of the body.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};

use axle_sema_facts::place::addr_taken;

use super::proofs::{ResultProofs, Sources};

/// The handles of one function whose launch is proven to hand its value to
/// the consumer.
pub(crate) struct AwaitedValues<'a> {
    proofs: ResultProofs<'a>,
    /// Locals every value of which is such a handle, or an array of them.
    proven: HashSet<LocalId>,
}

impl<'a> AwaitedValues<'a> {
    /// No local followed: only a launch written at the consuming site is seen.
    pub(crate) fn untraced(proofs: ResultProofs<'a>) -> Self {
        Self {
            proofs,
            proven: HashSet::new(),
        }
    }

    /// Follow every handle-carrying local of `f`.
    ///
    /// A greatest fixpoint: every local with a recorded write starts proven,
    /// and one is dropped once a write into it is not — a launch nothing
    /// proves, or a local already dropped. A value can only enter a local
    /// through a write, so what survives holds proven handles alone.
    ///
    /// A local written in any other way — an address taken, a capture, a
    /// compound store, a call argument a `mut` parameter may write back through
    /// — and an array of handles that appears anywhere but as an indexed or
    /// measured receiver or a join's operand is dropped up front: its contents
    /// could change where no write is recorded.
    pub(crate) fn of(f: &HirFunction, proofs: ResultProofs<'a>) -> Self {
        let handle_arrays = f
            .locals
            .iter()
            .filter(|l| is_handle_array(&l.ty))
            .map(|l| l.id)
            .collect();
        let mut scan = Writes {
            proofs,
            handle_arrays,
            sources: HashMap::new(),
            poisoned: HashSet::new(),
        };
        walk_hir_function(&mut scan, f);
        scan.poisoned.extend(addr_taken::collect(&f.body).locals);
        let mut table = Self {
            proofs,
            proven: scan
                .sources
                .keys()
                .copied()
                .filter(|local| !scan.poisoned.contains(local))
                .collect(),
        };
        loop {
            let kept: HashSet<LocalId> = table
                .proven
                .iter()
                .copied()
                .filter(|local| {
                    scan.sources
                        .get(local)
                        .is_some_and(|writes| writes.iter().all(|w| table.holds(w)))
                })
                .collect();
            if kept.len() == table.proven.len() {
                return table;
            }
            table.proven = kept;
        }
    }

    fn holds(&self, sources: &Sources) -> bool {
        sources.launches_proven && sources.locals.iter().all(|l| self.proven.contains(l))
    }

    /// `true` when every handle `future` evaluates to — or holds, for an array
    /// of them — resolves to a value its consumer owns.
    pub(crate) fn hands_over(&self, future: &HirExpr) -> bool {
        let mut sources = Sources::default();
        self.proofs.summarise(future, &mut sources);
        self.holds(&sources)
    }

    /// `true` when `value` is an `await` or a `.timeout(ms)` whose result this
    /// frame owns.
    ///
    /// A join's result array is minted by the join as it narrows the children,
    /// so its buffer is the awaiter's whatever the children were; whether its
    /// slots are is [`Self::join_slots_owned`]'s question.
    pub(crate) fn awaited_owned(&self, value: &HirExpr) -> bool {
        awaited_future(value)
            .is_some_and(|future| joined(future).is_some() || self.hands_over(future))
    }

    /// `true` when `value` awaits a join minted at the site and every child it
    /// joins hands its value over, so each slot of the result is the
    /// awaiter's.
    pub(crate) fn join_slots_owned(&self, value: &HirExpr) -> bool {
        awaited_future(value)
            .and_then(joined)
            .is_some_and(|futures| self.hands_over(futures))
    }
}

/// The handle an `await` or a `.timeout(ms)` consumes.
pub(super) fn awaited_future(value: &HirExpr) -> Option<&HirExpr> {
    let kind = &value.peel_transparent().kind;
    if let HirExprKind::Await(awaited) = kind {
        return Some(&awaited.future);
    }
    if let HirExprKind::AwaitTimeout(awaited) = kind {
        return Some(&awaited.future);
    }
    None
}

/// The futures array of the join `future` mints right here.
fn joined(future: &HirExpr) -> Option<&HirExpr> {
    let HirExprKind::JoinCreate(join) = &future.peel_transparent().kind else {
        return None;
    };
    Some(&join.futures)
}

/// `true` for an array whose elements are handles, at any depth.
fn is_handle_array(ty: &HirType) -> bool {
    let HirType::Array { elem, .. } = ty.peel_nullable() else {
        return false;
    };
    matches!(elem.peel_nullable(), HirType::Future(_)) || is_handle_array(elem)
}

/// Records every write into a local, and every local whose contents could
/// change without one.
struct Writes<'a> {
    proofs: ResultProofs<'a>,
    handle_arrays: HashSet<LocalId>,
    sources: HashMap<LocalId, Vec<Sources>>,
    poisoned: HashSet<LocalId>,
}

impl Writes<'_> {
    fn record(&mut self, local: LocalId, value: &HirExpr) {
        let mut sources = Sources::default();
        self.proofs.summarise(value, &mut sources);
        self.sources.entry(local).or_default().push(sources);
    }

    /// The handle array a bare read names, when it names one.
    fn handle_array(&self, expr: &HirExpr) -> Option<LocalId> {
        let HirExprKind::Local(local) = expr.kind else {
            return None;
        };
        self.handle_arrays.contains(&local).then_some(local)
    }
}

impl HirVisit for Writes<'_> {
    /// A block yielding a handle array hands it to whatever binds the block —
    /// the shape an array literal lowers to — and its scope ends there, so
    /// the yield is not an exposure.
    fn visit_block(&mut self, block: &HirBlock) {
        let yields_handle_array = block
            .result
            .as_deref()
            .is_some_and(|tail| self.handle_array(tail).is_some());
        if yields_handle_array {
            block.stmts.iter().for_each(|stmt| self.visit_stmt(stmt));
        } else {
            walk_hir_block(self, block);
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.record(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(assign) => {
                if let Some(local) = assign.target.local_root() {
                    self.record(local, &assign.value);
                }
            }

            // A write the table cannot read the value of.
            HirExprKind::Compound(_) | HirExprKind::IncDec(_) => {
                if let Some(local) = expr.lvalue_write_target().and_then(HirLValue::local_root) {
                    self.poisoned.insert(local);
                }
            }

            // The cleared positions of a handle array: read through, never
            // handed on.
            HirExprKind::Index(index) if self.handle_array(&index.receiver).is_some() => {
                self.visit_expr(&index.idx);
                return;
            }
            HirExprKind::ArrayLen(len) if self.handle_array(&len.receiver).is_some() => return,
            HirExprKind::JoinCreate(join) => {
                if let HirExprKind::ArrayConcat { segments, .. } = &join.futures.kind {
                    for segment in segments {
                        if self.handle_array(segment.inner()).is_none() {
                            self.visit_expr(segment.inner());
                        }
                    }
                    return;
                }
            }
            HirExprKind::Local(local) if self.handle_arrays.contains(local) => {
                self.poisoned.insert(*local);
            }

            // A callee may write back through a `mut` parameter, a store this
            // walk never sees.
            HirExprKind::Call(call) => {
                for arg in &call.args {
                    if let HirExprKind::Local(local) = arg.peel_transparent().kind {
                        self.poisoned.insert(local);
                    }
                }
            }
            HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::Local(_)
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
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
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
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
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // The receiver of an element store is the store's target, recorded
        // with its value; only the index is a read.
        if let HirLValue::Index { receiver, idx, .. } = lvalue {
            if self.handle_array(receiver).is_some() {
                self.visit_expr(idx);
                return;
            }
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(local) = source {
            self.poisoned.insert(*local);
        }
    }
}
