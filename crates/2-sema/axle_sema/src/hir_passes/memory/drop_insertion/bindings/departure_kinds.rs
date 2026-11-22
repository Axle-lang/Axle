//! Where each local of a body goes when it leaves the frame, in the ownership
//! kernel's departure kinds.
//!
//! Entry: the positions `bindings::value_positions` read over the untouched
//! body. Exit: per local, the distinct ways it leaves — its own reads at a
//! position that leaves the frame, and every way a local its value is written
//! into leaves — which an allocation site states as its departures.
//!
//! A local no position sends anywhere has no recorded departure. That is an
//! answer of its own, never folded into "handed on": the site states it as
//! such, and the kernel refuses an escaping value that departs nowhere.

use std::collections::HashMap;

use axle_hir::{ArgHandover, HirFunction, HirNodeId, LocalId};
use axle_sema_kernel::ownership::decide::{DepartureKind, LeakReason};

use super::sole_use_temps::SoleUseTemps;
use super::value_positions::{PositionFacts, ValuePosition, ValuePositions};

/// Where each value of one body goes: the positions read over the untouched
/// body, and the departures of its locals they add up to.
#[derive(Debug, Default)]
pub(in super::super) struct BodyDepartures {
    positions: ValuePositions,
    kinds: DepartureKinds,
}

impl BodyDepartures {
    /// The departures of `f`'s body, under `facts`, `temps` being the temps a
    /// struct literal of the body may take a value over from.
    pub(in super::super) fn of(
        f: &HirFunction,
        facts: PositionFacts<'_>,
        temps: &SoleUseTemps<'_>,
    ) -> Self {
        let positions = ValuePositions::of(f, facts, temps);
        let kinds = DepartureKinds::of(&positions);
        Self { positions, kinds }
    }

    /// What was recorded of the ways the binding `local` leaves.
    pub(in super::super) fn of_binding(&self, local: LocalId) -> RecordedDepartures {
        self.kinds.recorded(local)
    }

    /// What the position of the allocation `site`, read in place, recorded of
    /// where its value goes.
    pub(in super::super) fn in_place(&self, site: HirNodeId) -> InPlace {
        InPlace::at(self.positions.at(site), &self.kinds)
    }
}

/// The ways each local of a body leaves the frame, without repeats.
#[derive(Debug, Default)]
pub(in super::super) struct DepartureKinds {
    by_local: HashMap<LocalId, Vec<DepartureKind<HirNodeId>>>,
}

/// What the producers recorded of the ways one value leaves the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum RecordedDepartures {
    /// No position the producers read sends the value anywhere.
    Unrecorded,
    /// Exactly one way.
    One(DepartureKind<HirNodeId>),
    /// Several distinct ways: each hands the value to a holder that releases
    /// it, and which one a run takes is its path's.
    Several,
}

impl DepartureKinds {
    /// The departures each local of the body `positions` was read over takes.
    pub(in super::super) fn of(positions: &ValuePositions) -> Self {
        let mut kinds = Self::default();
        let mut written_into: Vec<(LocalId, LocalId)> = Vec::new();
        for (local, position) in positions.local_departures() {
            match position {
                ValuePosition::Departs(kind) => {
                    kinds.note(*local, kind.clone());
                }
                ValuePosition::Local(target) if target != local => {
                    written_into.push((*local, *target));
                }
                ValuePosition::Local(_) | ValuePosition::Param => {}
            }
        }
        kinds.inherit_through(&written_into);
        kinds
    }

    /// What was recorded of the ways `local` leaves.
    pub(in super::super) fn recorded(&self, local: LocalId) -> RecordedDepartures {
        match self.by_local.get(&local).map(Vec::as_slice) {
            None | Some([]) => RecordedDepartures::Unrecorded,
            Some([only]) => RecordedDepartures::One(only.clone()),
            Some([_, _, ..]) => RecordedDepartures::Several,
        }
    }

    /// Record that `local` leaves by `kind`; `true` when that way is new.
    fn note(&mut self, local: LocalId, kind: DepartureKind<HirNodeId>) -> bool {
        let kinds = self.by_local.entry(local).or_default();
        if kinds.contains(&kind) {
            return false;
        }
        kinds.push(kind);
        true
    }

    /// Give each source every way the local it is written into leaves, to a
    /// fixpoint: `let b = a; return b;` hands `a`'s value on as surely as
    /// `return a;` does. Bounded, since each round adds a way or stops.
    fn inherit_through(&mut self, written_into: &[(LocalId, LocalId)]) {
        loop {
            let mut grew = false;
            for (source, target) in written_into {
                let inherited = self.by_local.get(target).cloned().unwrap_or_default();
                for kind in inherited {
                    grew |= self.note(*source, kind);
                }
            }
            if !grew {
                return;
            }
        }
    }
}

/// What the position of a value no `let` binds recorded of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum InPlace {
    /// No position names where it goes.
    Unplaced,
    /// Its position is a door out of the frame.
    Departs(DepartureKind<HirNodeId>),
    /// It is written into a name of the frame, which leaves as recorded.
    WrittenInto(RecordedDepartures),
    /// It is written into a parameter's name, through which the frame holds
    /// it: the entry binding the walk gives that name (`bindings::own_params`,
    /// `bindings::caller_owned_params`).
    WrittenIntoParameter,
}

impl InPlace {
    /// What `position` records of the value read there.
    pub(in super::super) fn at(position: Option<&ValuePosition>, kinds: &DepartureKinds) -> Self {
        match position {
            None => InPlace::Unplaced,
            Some(ValuePosition::Departs(kind)) => InPlace::Departs(kind.clone()),
            Some(ValuePosition::Local(local)) => InPlace::WrittenInto(kinds.recorded(*local)),
            Some(ValuePosition::Param) => InPlace::WrittenIntoParameter,
        }
    }

    /// The departures of the value, whichever way its position recorded them.
    pub(in super::super) fn departures(&self) -> RecordedDepartures {
        match self {
            InPlace::Unplaced | InPlace::WrittenIntoParameter => RecordedDepartures::Unrecorded,
            InPlace::Departs(kind) => RecordedDepartures::One(kind.clone()),
            InPlace::WrittenInto(departures) => departures.clone(),
        }
    }
}

/// The departure a launch's handover of an argument the frame gives up is: the
/// task releases it, or nothing does because the handle is left open.
///
/// Only a handover [`ArgHandover::frame_gives_up`] holds is a departure; the
/// others leave the value with the frame and answer `None`.
pub(super) fn handed_over_kind(handover: &ArgHandover) -> Option<DepartureKind<HirNodeId>> {
    match handover {
        ArgHandover::Abandoned => Some(DepartureKind::Leaks {
            reason: LeakReason::HandleAbandoned,
        }),
        ArgHandover::Transferred(_) => Some(DepartureKind::Launch),
        ArgHandover::RootTransferred { .. } | ArgHandover::Lent | ArgHandover::CoOwned { .. } => {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirConditional, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType,
        HirVariableDecl,
    };

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, with_program_tables,
    };
    use crate::tests;

    const LOCAL: LocalId = LocalId::new(3);

    /// What `function` of `source` records of the ways its local `name` leaves.
    fn recorded_of(source: &str, function: &str, name: &str) -> RecordedDepartures {
        let program = tests::analyze_code_uninlined(source);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let local = f
            .locals
            .iter()
            .find(|l| l.name == name)
            .expect("the fixture declares the local");
        with_program_tables(&program, |tables| {
            let temps = tables.sole_use_temps(f);
            let positions = ValuePositions::of(f, tables.position_facts(), &temps);
            DepartureKinds::of(&positions).recorded(local.id)
        })
    }

    const OWN_SINK: &str = "fn sink(own xs : i64[]) : void {}
";

    #[test]
    fn test_departure_kinds_one_way_twice_is_one() {
        let mut kinds = DepartureKinds::default();
        assert!(kinds.note(LOCAL, DepartureKind::OwnParam));
        assert!(!kinds.note(LOCAL, DepartureKind::OwnParam));
        assert_eq!(
            kinds.recorded(LOCAL),
            RecordedDepartures::One(DepartureKind::OwnParam)
        );
    }

    #[test]
    fn test_departure_kinds_two_ways_are_several_and_none_is_unrecorded() {
        let mut kinds = DepartureKinds::default();
        assert_eq!(kinds.recorded(LOCAL), RecordedDepartures::Unrecorded);
        kinds.note(LOCAL, DepartureKind::OwnParam);
        kinds.note(LOCAL, DepartureKind::Field);
        assert_eq!(kinds.recorded(LOCAL), RecordedDepartures::Several);
    }

    #[test]
    fn test_departure_kinds_an_abandoned_handle_is_a_declared_leak() {
        let kind = handed_over_kind(&ArgHandover::Abandoned);
        assert_eq!(
            kind,
            Some(DepartureKind::Leaks {
                reason: LeakReason::HandleAbandoned
            })
        );
    }

    #[test]
    fn test_departure_kinds_a_lent_argument_is_no_departure() {
        assert_eq!(handed_over_kind(&ArgHandover::Lent), None);
    }

    #[test]
    fn test_departure_kinds_a_local_passed_to_an_own_parameter_is_an_own_param() {
        let source = format!(
            "{OWN_SINK}fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    sink(a);
    return 0;
}}"
        );
        assert_eq!(
            recorded_of(&source, "caller", "a"),
            RecordedDepartures::One(DepartureKind::OwnParam)
        );
    }

    #[test]
    fn test_departure_kinds_a_local_stored_into_a_field_is_a_field() {
        let source = "class Keeper {
    pub(file) data : i64[] | null;

    constructor() {}
}
fn park(mut s : Keeper) : i64 {
    let mut a : i64[] = new i64[4];
    s.data = a;
    return 0;
}";
        assert_eq!(
            recorded_of(source, "park", "a"),
            RecordedDepartures::One(DepartureKind::Field)
        );
    }

    const NODE_PAIR: &str = "class Node {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
}
struct Pair {
    a : Node;
    k : i32 = 0;
}
";

    #[test]
    fn test_departure_kinds_a_name_a_local_literal_carries_departs_nowhere() {
        let source = format!(
            "{NODE_PAIR}fn named(n : i32) : i32 {{
    let node : Node = new Node(n);
    let p : Pair = Pair {{ a: node, k: 1 }};
    return p.k;
}}"
        );
        assert_eq!(
            recorded_of(&source, "named", "node"),
            RecordedDepartures::Unrecorded
        );
    }

    #[test]
    fn test_departure_kinds_a_name_a_returned_literal_carries_leaves_with_it() {
        let source = format!(
            "{NODE_PAIR}fn give(n : i32) : Pair {{
    let node : Node = new Node(n);
    let p : Pair = Pair {{ a: node, k: 1 }};
    return p;
}}"
        );
        assert_eq!(
            recorded_of(&source, "give", "node"),
            RecordedDepartures::One(DepartureKind::HandedOn)
        );
    }

    #[test]
    fn test_departure_kinds_a_local_launched_with_is_a_launch() {
        let source = "fn sum(a : i32[]) : i32 {
    return a[0];
}
fn start(n : i32) : Future<i32> {
    let mut a : i32[] = new i32[n];
    return spawn sum(a);
}";
        assert_eq!(
            recorded_of(source, "start", "a"),
            RecordedDepartures::One(DepartureKind::Launch)
        );
    }

    #[test]
    fn test_departure_kinds_a_local_that_stays_is_unrecorded() {
        let source = "fn peek(xs : i64[]) : i64 {
    return xs[0];
}
fn caller() : i64 {
    let mut a : i64[] = new i64[4];
    return peek(a);
}";
        assert_eq!(
            recorded_of(source, "caller", "a"),
            RecordedDepartures::Unrecorded
        );
    }

    #[test]
    fn test_departure_kinds_a_returned_or_thrown_local_is_handed_on() {
        let source = "exception Bad { constructor(m : string) { super(m); } }
class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
fn make(v : i32) : Node {
    let n : Node = new Node(v);
    return n;
}
fn fail() : void ! Bad {
    let e : Bad = new Bad(\"no\");
    throw e;
}";
        let handed_on = RecordedDepartures::One(DepartureKind::HandedOn);
        assert_eq!(recorded_of(source, "make", "n"), handed_on);
        assert_eq!(recorded_of(source, "fail", "e"), handed_on);
    }

    /// Built by hand: the pass lowers a `drop` once it has read it, so an
    /// analysed program no longer holds the statement this reads.
    /// `c ? local : local`, under an id no minter issued: what a synthesised
    /// branch carries.
    fn synthetic_branch_of(local: LocalId) -> HirExpr {
        let span = Span::new(0, 1);
        let cond = HirExpr::new(
            HirNodeId::new(50),
            span,
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let branch = HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(local_operand(local.0)),
            else_expr: Box::new(local_operand(local.0)),
        };
        HirExpr::new(
            HirNodeId::SYNTHETIC,
            span,
            local_operand(local.0).ty,
            HirExprKind::Ternary(branch),
        )
    }

    /// Two synthesised branches share their id: the one bound to a name and
    /// the one returned. The returned one's arms leave the frame; read through
    /// the first branch's position they would be written into its name, and
    /// the frame would release a value it hands its caller.
    #[test]
    fn test_departure_kinds_two_synthesised_branches_keep_their_own_positions() {
        const BOUND: LocalId = LocalId::new(4);
        const RETURNED: LocalId = LocalId::new(5);
        const BINDING: LocalId = LocalId::new(6);
        let program = tests::analyze_code_uninlined("fn scenario() : void {}");
        let span = Span::new(0, 1);
        let bound = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: BINDING,
                name: "binding".to_string(),
                ty: local_operand(BOUND.0).ty,
                init: Some(synthetic_branch_of(BOUND)),
                mutability: Default::default(),
            }),
            span,
        );
        let returned = HirStmt::new(
            HirStmtKind::Return(Some(synthetic_branch_of(RETURNED))),
            span,
        );
        let f = HirFunction {
            body: HirBlock::new(vec![bound, returned], span),
            ..Default::default()
        };
        let recorded = with_program_tables(&program, |tables| {
            let temps = tables.sole_use_temps(&f);
            let positions = ValuePositions::of(&f, tables.position_facts(), &temps);
            DepartureKinds::of(&positions)
        });
        assert_eq!(
            recorded.recorded(RETURNED),
            RecordedDepartures::One(DepartureKind::HandedOn),
            "the returned branch's arms leave by the return, whatever id the branch carries"
        );
        assert_eq!(recorded.recorded(BOUND), RecordedDepartures::Unrecorded);
    }

    #[test]
    fn test_departure_kinds_a_dropped_local_is_dropped() {
        let program = tests::analyze_code_uninlined("fn scenario() : void {}");
        let span = Span::new(0, 1);
        let dropped = HirStmt::new(HirStmtKind::Free(local_operand(LOCAL.0)), span);
        let f = HirFunction {
            body: HirBlock::new(vec![dropped], span),
            ..Default::default()
        };
        let recorded = with_program_tables(&program, |tables| {
            let temps = tables.sole_use_temps(&f);
            let positions = ValuePositions::of(&f, tables.position_facts(), &temps);
            DepartureKinds::of(&positions).recorded(LOCAL)
        });
        assert_eq!(recorded, RecordedDepartures::One(DepartureKind::Dropped));
    }

    /// A value written into a second name goes wherever that name goes.
    #[test]
    fn test_departure_kinds_a_local_inherits_the_departures_of_the_name_it_is_written_into() {
        let source = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
fn relay(v : i32) : Node {
    let a : Node = new Node(v);
    let b : Node = a;
    return b;
}";
        assert_eq!(
            recorded_of(source, "relay", "a"),
            RecordedDepartures::One(DepartureKind::HandedOn)
        );
    }
}
