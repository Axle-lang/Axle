//! The pass body: per-function local verdicts, then the call-graph fixpoint of
//! which functions are guaranteed to return.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::TerminationInfo;

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::query::destructors::DtorIndex;
use axle_hir::visitor::HirVisit;

use axle_sema_facts::call::released::ReleasedBodies;
use axle_sema_facts::call::resolve::CtorIndex;
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::place::addr_taken;
use axle_sema_kernel::dataflow;

use super::walker::TerminationWalker;

pub(crate) fn compute(program: &mut HirProgram) {
    let ctors = CtorIndex::build(program);
    let destructors = DtorIndex::build(program);
    let trait_rows = TraitRows::of(program);
    let locals: Vec<(FunctionId, LocalTermination)> = program
        .iter_user_functions()
        .map(|f| {
            (
                f.id,
                classify_local(program, &ctors, &destructors, &trait_rows, f),
            )
        })
        .collect();
    // A `extern "C"` declaration has no Axle body to walk. It is a C-ABI leaf
    // the compiler ships, so it is seeded as proven rather than denied —
    // see the module `//!` on why denying it would forfeit the attribute
    // program-wide without closing a reachable hazard.
    let natives: HashSet<FunctionId> = program
        .functions
        .iter()
        .filter(|f| f.is_native)
        .map(|f| f.id)
        .collect();
    let proven = will_return_fixpoint(&locals, natives);
    let entries: Vec<(FunctionId, TerminationInfo)> = locals
        .iter()
        .map(|(id, l)| (*id, l.info(&proven)))
        .filter(|(_, info)| *info != TerminationInfo::default())
        .collect();
    for (id, info) in entries {
        program.termination.insert(id, info);
    }
}

/// The per-function facts the whole-program fixpoint consumes. Every
/// field is a *hazard* flag, so the all-false default is the optimistic
/// end and each walker finding only ever removes a proof.
#[derive(Default)]
pub(super) struct LocalTermination {
    /// The body contains a loop of any kind — it may not terminate.
    pub(super) has_loop: bool,
    /// The body contains a loop whose forward progress is unproven.
    pub(super) has_unproven_loop: bool,
    /// A call appears inside some loop body or header.
    pub(super) call_in_loop: bool,
    /// A call whose target does not resolve to a user function: no body
    /// to prove, so it may never return.
    pub(super) has_opaque_call: bool,
    /// The user callees called anywhere in the body.
    pub(super) callees: HashSet<FunctionId>,
}

impl LocalTermination {
    /// `true` when every call this body issues reaches a callee already
    /// proven to return. `proven` is keyed by `FunctionId`, the same
    /// space the fixpoint carries and `callees` is compared against.
    fn callees_return(&self, proven: &HashSet<FunctionId>) -> bool {
        !self.has_opaque_call && self.callees.iter().all(|c| proven.contains(c))
    }

    /// Project the local facts onto the two attribute-bearing flags,
    /// against a settled `will_return` fixpoint.
    fn info(&self, proven: &HashSet<FunctionId>) -> TerminationInfo {
        let callees_return = self.callees_return(proven);
        TerminationInfo {
            will_return: !self.has_loop && callees_return,
            must_progress: !self.has_unproven_loop && !self.call_in_loop && callees_return,
        }
    }
}

/// Least fixpoint of `will_return` over the direct-call graph, seeded
/// with the body-less `natives`.
///
/// Only ever *adds*: a function enters the set once its body is loop-free
/// and every one of its callees is already in it. A recursive cycle —
/// direct or mutual — can therefore never enter, since each member would
/// have to be proven before itself. That is exactly the unbounded-recursion
/// hazard, closed without an explicit SCC search.
///
/// The candidate universe is every raw id the proof can name: the body-less
/// `natives`, admitted unconditionally (a C-ABI leaf is assumed to return),
/// and the user functions, admitted once loop-free with every callee already
/// proven. The admission predicate is monotone in the proven set, so the
/// kernel's iterate-until-stable growth converges to a set independent of
/// candidate order. It is what
/// [`LocalTermination::info`] reads.
pub(super) fn will_return_fixpoint(
    locals: &[(FunctionId, LocalTermination)],
    natives: HashSet<FunctionId>,
) -> HashSet<FunctionId> {
    // Recover a candidate's per-function facts from the id the kernel
    // hands the predicate. Only user functions have a `LocalTermination`;
    // a native id resolves to `None` and is admitted on that absence.
    let by_id: HashMap<FunctionId, &LocalTermination> =
        locals.iter().map(|(id, l)| (*id, l)).collect();
    let candidates: Vec<FunctionId> = natives
        .iter()
        .copied()
        .chain(locals.iter().map(|(id, _)| *id))
        .collect();

    dataflow::grow_fixpoint(&candidates, |id, proven| match by_id.get(&id) {
        Some(l) => !l.has_loop && l.callees_return(proven),
        None => true,
    })
}

fn classify_local(
    program: &HirProgram,
    ctors: &CtorIndex,
    destructors: &DtorIndex,
    trait_rows: &TraitRows,
    f: &HirFunction,
) -> LocalTermination {
    let address_taken = addr_taken::collect(&f.body);
    let mut walker = TerminationWalker {
        program,
        ctors,
        released: ReleasedBodies {
            program,
            destructors,
        },
        trait_rows,
        addr_taken: &address_taken,
        local: LocalTermination::default(),
        loop_depth: 0,
    };
    walker.visit_block(&f.body);
    walker.local
}
