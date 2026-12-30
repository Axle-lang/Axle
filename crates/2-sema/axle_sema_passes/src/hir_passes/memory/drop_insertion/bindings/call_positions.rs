//! Where the arguments of a call, an awaited call and a launch go: with the
//! callee, with the task, or wherever the result that may be one of them goes.
//!
//! Entry: the node [`super::value_positions`]'s walk stands on. Exit: its
//! arguments placed, before the walk descends into them.

use std::ptr;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::DepartureKind;

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};

use super::value_positions::{PositionScan, ValuePosition};

impl PositionScan<'_> {
    /// The arguments `call` keeps go with the callee, or into the container a
    /// move-in slot stores them in; the arguments its result may be go where
    /// the result goes.
    pub(super) fn place_call_arguments(&mut self, call: &HirExpr, here: Option<&ValuePosition>) {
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
        self.forward_arguments_named_by(call, here);
    }

    /// The arguments the result of the awaited call may be go where the awaited
    /// value goes, as they do for the same call written without the `await`.
    pub(super) fn place_awaited_arguments(
        &mut self,
        awaited: &HirExpr,
        future: &HirExpr,
        here: Option<&ValuePosition>,
    ) {
        self.awaited_launches
            .insert(ptr::from_ref(future.peel_transparent()));
        self.forward_arguments_named_by(awaited, here);
    }

    /// The call leaves with the launch. Each of its arguments leaves by its
    /// handover's door, or with the launch when the callee keeps it or the
    /// result may name it: its storage is then in use after the task has ended.
    ///
    /// An argument that leaves by neither door is lent, with every local it is
    /// read through.
    ///
    /// A named argument the result of an awaited launch may be stays with the
    /// frame, which reads that result as the call's own value and releases the
    /// name after it.
    pub(super) fn place_launch(&mut self, launch: &HirExpr, spawn: &HirSpawn) {
        let launched = || ValuePosition::Departs(DepartureKind::Launch);
        self.launched_calls.insert(ptr::from_ref(&*spawn.call));
        self.place(&spawn.call, launched());

        let calls = self.facts.calls;
        let result_names_an_argument = calls.results.result_may_borrow_arguments(&spawn.call);
        let awaited_here = self.awaited_launches.contains(&ptr::from_ref(launch));
        for (index, arg) in spawn.launch_args().iter().enumerate() {
            let read_through_the_result = awaited_here && arg.peel_to_local().is_some();
            let leaves_with_the_launch = calls.keeps_argument(&spawn.call, index)
                || (result_names_an_argument && !read_through_the_result);
            let by_launch = leaves_with_the_launch.then_some(DepartureKind::Launch);
            let by_handover = spawn.arg_handover(index).departure();
            match by_handover.or(by_launch) {
                Some(kind) => self.place(arg, ValuePosition::Departs(kind)),
                None => self.positions.lent_to_tasks.extend(arg.local_reads()),
            }
        }
        for (root, _) in spawn.handed_roots() {
            self.positions.local_departures.push((root, launched()));
        }
    }

    fn forward_arguments_named_by(&mut self, result: &HirExpr, here: Option<&ValuePosition>) {
        for arg in self.facts.results.arguments_named_by(result) {
            self.forward(arg, here);
        }
    }

    /// Where argument `index` of `call` goes when the call keeps it, read from
    /// the one answer to who holds it (`CallMoves::argument_holders`) that the
    /// caller's withheld release reads too.
    fn kept_argument_kind(&self, call: &HirExpr, index: usize) -> Option<DepartureKind<HirNodeId>> {
        let holders = self.facts.calls.argument_holders(call, index);
        match (holders.callee || holders.coroutine_frame, holders.container) {
            (true, _) => Some(DepartureKind::OwnParam),
            (false, true) => Some(DepartureKind::Container),
            (false, false) => None,
        }
    }
}
