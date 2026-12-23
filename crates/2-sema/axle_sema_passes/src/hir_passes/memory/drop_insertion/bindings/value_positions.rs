//! Where a value written at one point of a body goes, read off the position it
//! is written in.
//!
//! The escape verdict says that an allocation leaves its frame; it does not say
//! through which door. A value in a `return` or a `throw`, in a field, a slot,
//! an argument the callee keeps or a launch leaves by that door, and a value
//! written into a binding goes wherever the binding goes. This module reads
//! each position once, so the departure an allocation read in place states and
//! the departures a local's reads add are the same reading.
//!
//! A position forwards through what only carries a value: a cast, the arms of a
//! branch, the tail of a block, either side of a `??`, the place a `*&` names,
//! the arguments a call's result may be (an awaited call's too), and the
//! fields a struct literal does not take over. Every other expression gives its
//! operands no position, and an operand with none states no departure.
//!
//! The walk keys what it has placed by the node's address, never by its id:
//! every node no minter issued carries `HirNodeId::SYNTHETIC`, so two of them
//! would share one entry, and a branch would hand its arms the position of an
//! unrelated node read earlier. Only the answer it exports, read by id once the
//! walk is over, is keyed by id, and holds only ids that name one node.
//!
//! Entry: the untouched body. Exit: the position of every node one was read
//! for whose id names it alone, and the position of every local read at one.

use std::collections::{HashMap, HashSet};
use std::ptr;

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::DepartureKind;

use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind, HirLValue, HirStructInit};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::reclaim::field_value_is_fresh;

use super::call_moves::CallMoves;
use super::sole_use_temps::{LiteralSources, SoleUseTemps};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// Where the value at one position goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum ValuePosition {
    /// It leaves the frame by this door.
    Departs(DepartureKind<HirNodeId>),
    /// It is written into this local, and goes where the local goes.
    Local(LocalId),
    /// It is written into a parameter's name, through which the frame holds
    /// it.
    Param,
}

/// The program tables a position is read against.
#[derive(Clone, Copy)]
pub(in super::super) struct PositionFacts<'a> {
    /// Which arguments a call keeps past its return.
    pub(in super::super) calls: CallMoves<'a>,
    /// Which arguments a call's result may be.
    pub(in super::super) results: CalleeReturns<'a>,
}

/// The positions of one body.
#[derive(Debug, Default)]
pub(in super::super) struct ValuePositions {
    by_node: HashMap<HirNodeId, ValuePosition>,
    /// Each local read at a position, and each object a launch hands over
    /// through a chain of field reads, with where it goes.
    local_departures: Vec<(LocalId, ValuePosition)>,
}

impl ValuePositions {
    /// The positions of `f`'s body, under `facts`, `temps` being the temps a
    /// struct literal of the body may take a value over from.
    pub(in super::super) fn of(
        f: &HirFunction,
        facts: PositionFacts<'_>,
        temps: &SoleUseTemps<'_>,
    ) -> Self {
        let mut scan = PositionScan {
            facts,
            literals: LiteralSources {
                temps,
                callees: facts.results,
            },
            positions: Self::default(),
            placed: HashMap::new(),
            launched_calls: HashSet::new(),
        };
        if f.body_yields_value() {
            if let Some(result) = &f.body.result {
                scan.place(result, ValuePosition::Departs(DepartureKind::HandedOn));
            }
        }
        scan.visit_block(&f.body);
        scan.positions
    }

    /// Where the value of the node `id` goes, `None` when no position read
    /// names it, or when `id` names no single node.
    pub(in super::super) fn at(&self, id: HirNodeId) -> Option<&ValuePosition> {
        self.by_node.get(&id)
    }

    /// Each local read at a position, and each object a launch hands over
    /// through a chain of field reads, with where it goes.
    pub(in super::super) fn local_departures(&self) -> &[(LocalId, ValuePosition)] {
        &self.local_departures
    }
}

/// The walk that reads each position, parents before their operands.
struct PositionScan<'a> {
    facts: PositionFacts<'a>,
    /// What decides which fields a struct literal takes over.
    literals: LiteralSources<'a>,
    positions: ValuePositions,
    /// The position of each node placed so far, by its address: the body is
    /// not rewritten while the walk runs, so an address names one node where
    /// an id may name several.
    placed: HashMap<*const HirExpr, ValuePosition>,
    /// The calls a launch makes, by address: their arguments go where the
    /// launch's handover says, never where the call alone would send them.
    launched_calls: HashSet<*const HirExpr>,
}

impl PositionScan<'_> {
    /// Record that `expr`'s value goes to `position`, and so does the place
    /// it names through the wrappers that name the same storage.
    ///
    /// A node an enclosing reading already placed keeps that position: the
    /// outermost reading is where the value ends up. A local read is recorded
    /// at every reading, since each one is a place the value goes.
    fn place(&mut self, expr: &HirExpr, position: ValuePosition) {
        if let HirExprKind::Local(local) = expr.kind {
            self.positions
                .local_departures
                .push((local, position.clone()));
        }
        let at = ptr::from_ref(expr);
        if self.placed.contains_key(&at) {
            return;
        }
        self.placed.insert(at, position.clone());
        if expr.id.names_one_node() {
            self.positions.by_node.insert(expr.id, position.clone());
        }
        let named = expr.peel_transparent();
        if !ptr::eq(named, expr) {
            self.place(named, position);
        }
    }

    /// Hand `expr` the position its carrier `carrier` was read at, if any.
    fn forward(&mut self, expr: &HirExpr, carrier: Option<&ValuePosition>) {
        if let Some(position) = carrier {
            self.place(expr, position.clone());
        }
    }

    /// The arguments `call` keeps go with the callee, or into the container a
    /// move-in slot stores them in; the arguments its result may be go where
    /// the result goes.
    fn place_call_arguments(&mut self, call: &HirExpr, here: Option<&ValuePosition>) {
        let HirExprKind::Call(payload) = &call.kind else {
            return;
        };
        if !self.launched_calls.contains(&ptr::from_ref(call)) {
            for (index, arg) in payload.args.iter().enumerate() {
                if let Some(kind) = self.kept_argument_kind(call, index) {
                    self.place(arg, ValuePosition::Departs(kind));
                }
            }
        }
        for arg in self.facts.results.arguments_named_by(call) {
            self.forward(arg, here);
        }
    }

    /// Where argument `index` of `call` goes when the call keeps it, read from
    /// the one answer to who holds it ([`CallMoves::argument_holders`]) that the
    /// caller's withheld release reads too.
    fn kept_argument_kind(&self, call: &HirExpr, index: usize) -> Option<DepartureKind<HirNodeId>> {
        let holders = self.facts.calls.argument_holders(call, index);
        match (holders.callee || holders.coroutine_frame, holders.container) {
            (true, _) => Some(DepartureKind::OwnParam),
            (false, true) => Some(DepartureKind::Container),
            (false, false) => None,
        }
    }

    /// The arguments the result of the awaited call may be go where the awaited
    /// value goes, as they do for the same call written without the `await`.
    fn place_awaited_arguments(&mut self, awaited: &HirExpr, here: Option<&ValuePosition>) {
        for arg in self.facts.results.arguments_named_by(awaited) {
            self.forward(arg, here);
        }
    }

    /// The arguments an allocation's constructor keeps go into the object, and
    /// an object whose constructor may park its receiver leaves where it is
    /// built, for a place the frame does not reclaim.
    fn place_allocation(&mut self, alloc: &HirExpr, here: Option<&ValuePosition>) {
        let facts = self.facts.calls.facts;
        for arg in facts.allocation_ctor_args(alloc) {
            if arg.retains() {
                self.place(arg.value, ValuePosition::Departs(DepartureKind::Field));
            }
        }
        if !facts.allocation_may_park_receiver(alloc) {
            return;
        }
        let parked = ValuePosition::Departs(DepartureKind::HandedOn);
        match here {
            Some(ValuePosition::Local(local)) => {
                self.positions.local_departures.push((*local, parked));
            }
            None => self.place(alloc, parked),
            Some(ValuePosition::Departs(_) | ValuePosition::Param) => {}
        }
    }

    /// A field the literal takes over leaves by the field door; one it only
    /// carries goes where the literal goes, and its owner keeps releasing it.
    ///
    /// The release of a `let` asks the same question of the whole literal
    /// (`ledger::acquisition`): one that takes every field over owns them and
    /// releases them with itself; one that does not releases none. Sending a
    /// carried value into the field would leave it with no releaser at all.
    fn place_literal_fields(&mut self, init: &HirStructInit, here: Option<&ValuePosition>) {
        for field in &init.fields {
            match field_value_is_fresh(&field.value, &self.literals) {
                true => self.place(&field.value, ValuePosition::Departs(DepartureKind::Field)),
                false => self.forward(&field.value, here),
            }
        }
    }

    fn place_all(&mut self, values: &[HirExpr], kind: DepartureKind<HirNodeId>) {
        for value in values {
            self.place(value, ValuePosition::Departs(kind.clone()));
        }
    }
}

impl HirVisit for PositionScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let handed_on = || ValuePosition::Departs(DepartureKind::HandedOn);
        match &stmt.kind {
            HirStmtKind::Return(Some(value)) => self.place(value, handed_on()),
            HirStmtKind::Throw(throw) => self.place(&throw.value, handed_on()),
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.place(init, ValuePosition::Local(decl.local));
                }
            }
            HirStmtKind::Free(operand) => {
                self.place(operand, ValuePosition::Departs(DepartureKind::Dropped));
            }
            HirStmtKind::SuperCall(call) => self.place_all(&call.args, DepartureKind::Field),
            // No value written here leaves the frame by a door of its own:
            // control flow descends, and a cleanup acts on a value already placed.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(None)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        let recorded = self.placed.get(&ptr::from_ref(expr)).cloned();
        let here = recorded.as_ref();
        match &expr.kind {
            HirExprKind::Cast(cast) => self.forward(&cast.expr, here),
            HirExprKind::Ternary(branch) => {
                self.forward(&branch.then_expr, here);
                self.forward(&branch.else_expr, here);
            }
            HirExprKind::Match(m) => {
                for arm in &m.arms {
                    self.forward(&arm.body, here);
                }
            }
            HirExprKind::MatchType(m) => {
                for arm in &m.arms {
                    self.forward(&arm.body, here);
                }
            }
            HirExprKind::NullCoalesce(coalesce) => {
                self.forward(&coalesce.lhs, here);
                self.forward(&coalesce.rhs, here);
            }
            HirExprKind::Block(block) => {
                if let Some(result) = &block.result {
                    self.forward(result, here);
                }
            }
            HirExprKind::Call(_) => self.place_call_arguments(expr, here),
            HirExprKind::Await(_) => self.place_awaited_arguments(expr, here),
            HirExprKind::Assign(assign) => {
                let position = match &assign.target {
                    HirLValue::Local(local) => Some(ValuePosition::Local(*local)),
                    HirLValue::Param(_) => Some(ValuePosition::Param),
                    // An array slot is a container; every other place an
                    // outliving value is written through is a field.
                    HirLValue::Index { .. } => {
                        Some(ValuePosition::Departs(DepartureKind::Container))
                    }
                    HirLValue::Field { .. } | HirLValue::Deref(_) => {
                        Some(ValuePosition::Departs(DepartureKind::Field))
                    }
                    HirLValue::Error => None,
                };
                if let Some(position) = position {
                    self.place(&assign.value, position);
                }
            }
            HirExprKind::StructInit(init) => self.place_literal_fields(init, here),
            HirExprKind::TupleInit(values) => self.place_all(values, DepartureKind::Field),
            HirExprKind::EnumCtor { payload, .. } => self.place_all(payload, DepartureKind::Field),
            HirExprKind::ArrayInit(values)
            | HirExprKind::HeapArrayInit {
                elements: values, ..
            } => self.place_all(values, DepartureKind::Container),
            HirExprKind::ArrayConcat { segments, .. } => {
                for segment in segments {
                    let (HirArraySegment::One(value) | HirArraySegment::Spread(value)) = segment;
                    self.place(value, ValuePosition::Departs(DepartureKind::Container));
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                self.place(value, ValuePosition::Departs(DepartureKind::Container));
            }
            // The operand was owned until here, and is counted from here: a
            // `share` on some paths leaves the frame owning it on the others.
            HirExprKind::ShareOwned(inner) => {
                self.place(inner, ValuePosition::Departs(DepartureKind::IntoCount));
            }
            HirExprKind::Spawn(spawn) => {
                let launched: &HirExpr = &spawn.call;
                self.launched_calls.insert(ptr::from_ref(launched));
                self.place(&spawn.call, ValuePosition::Departs(DepartureKind::Launch));
                // A result that may name an argument keeps its storage in use
                // after the task has ended.
                let calls = self.facts.calls;
                let named_by_the_result = calls.results.result_may_borrow_arguments(&spawn.call);
                for (index, arg) in spawn.launch_args().iter().enumerate() {
                    let handover = spawn.arg_handover(index);
                    let kept = named_by_the_result || calls.keeps_argument(&spawn.call, index);
                    let by_launch = kept.then_some(DepartureKind::Launch);
                    if let Some(kind) = handover.departure().or(by_launch) {
                        self.place(arg, ValuePosition::Departs(kind));
                    }
                }
                for (root, _) in spawn.handed_roots() {
                    let launched = ValuePosition::Departs(DepartureKind::Launch);
                    self.positions.local_departures.push((root, launched));
                }
            }
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.place_allocation(expr, here),
            // Operands read for their value, never written anywhere that
            // outlives the expression.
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
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;
    use crate::tests;

    const NODE: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
";

    /// Every heap allocation of a body, in the order it is written.
    #[derive(Default)]
    struct Allocations {
        found: Vec<HirNodeId>,
    }

    impl HirVisit for Allocations {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if matches!(expr.kind, HirExprKind::HeapAlloc(_)) {
                self.found.push(expr.id);
            }
            walk_hir_expr(self, expr);
        }
    }

    /// The position each heap allocation of `function` in `source` is read at.
    fn allocation_positions(source: &str, function: &str) -> Vec<Option<ValuePosition>> {
        let program = tests::analyze_code_uninlined(&format!("{NODE}{source}"));
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let mut allocations = Allocations::default();
        allocations.visit_block(&f.body);
        with_program_tables(&program, |tables| {
            let temps = tables.sole_use_temps(f);
            let positions = ValuePositions::of(f, tables.position_facts(), &temps);
            allocations
                .found
                .iter()
                .map(|id| positions.at(*id).cloned())
                .collect()
        })
    }

    #[test]
    fn test_value_positions_a_returned_allocation_is_handed_on() {
        let positions = allocation_positions(
            "fn make(v : i32) : Node {
    return new Node(v);
}",
            "make",
        );
        assert_eq!(
            positions,
            vec![Some(ValuePosition::Departs(DepartureKind::HandedOn))]
        );
    }

    /// Each arm of a branch goes where the branch's value goes.
    #[test]
    fn test_value_positions_branch_arms_go_where_the_branch_goes() {
        let positions = allocation_positions(
            "fn pick(c : bool) : Node {
    let n : Node = c ? new Node(1) : new Node(2);
    return n;
}",
            "pick",
        );
        assert_eq!(positions.len(), 2);
        assert!(
            positions
                .iter()
                .all(|position| matches!(position, Some(ValuePosition::Local(_)))),
            "{positions:?}"
        );
    }

    #[test]
    fn test_value_positions_an_allocation_stored_into_a_field_is_a_field() {
        let positions = allocation_positions(
            "class Holder {
    pub n : Node | null;
    constructor() {}
}
fn fill(mut h : Holder) : void {
    h.n = new Node(3);
}",
            "fill",
        );
        assert_eq!(
            positions,
            vec![Some(ValuePosition::Departs(DepartureKind::Field))]
        );
    }
}
