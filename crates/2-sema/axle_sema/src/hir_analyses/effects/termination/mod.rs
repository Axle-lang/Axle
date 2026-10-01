//! Per-function termination / forward-progress analysis.
//!
//! Targets `mustprogress`; `will_return` is its callee gate and never LLVM's
//! `willreturn`, which a trap-ending path would violate ([`TerminationInfo`]).
//! Populates [`HirProgram::termination`] with a [`TerminationInfo`] per function so
//! codegen can attach the matching LLVM attribute.
//!
//! Entry: a whole [`HirProgram`] — **whole-program**, not per-function, because a
//! caller returns only if its callees do. Exit: one `TerminationInfo` per non-default
//! user function.
//!
//! The two proofs are one-sided: a `false` only forfeits an optimisation, a `true` is a
//! claim the optimiser may act on destructively. `will_return` requires no loop of any
//! kind and every call reaching a callee already proven to return; `must_progress`
//! admits a proven-bounded counted `for` but admits no call inside a loop — a callee
//! proven to *return* might still not return *promptly*, and a bounded loop calling
//! anything is not the vectorisable shape the attribute serves.
//!
//! The per-function scan ([`walker::TerminationWalker`]) reduces each body to the
//! hazard flags [`LocalTermination`] carries — `has_loop`, `has_unproven_loop`,
//! `call_in_loop`, `has_opaque_call`, and the user `callees`. Every field is a *hazard*,
//! so the all-false default is the optimistic end and a finding only ever removes a
//! proof, the conservative direction for a claim the optimiser acts on destructively.
//! [`loop_class`] decides whether a loop's count is proven, [`counted_for`] collects the
//! address-taken bindings a `for` over a range cannot be assumed to terminate on, and
//! [`call_edges`] supplies the constructor / destructor lookup.
//!
//! The hazard lives in Axle bodies, so a *least* fixpoint ([`will_return_fixpoint`])
//! over the direct-call graph closes mutual recursion and an acyclic call to a
//! non-returning callee at once: a function enters the proven set only once its body is
//! loop-free and every callee is already in it, so no recursive cycle can enter without
//! an explicit SCC search. The walk records the constructor / destructor edges sema
//! inserts, which carry no `Call` node to see. An unresolved edge is opaque — the
//! conservative direction, denying the proof — while a body-less `extern "C"` C-ABI leaf
//! the compiler ships is seeded as proven, since denying it would forfeit the attribute
//! program-wide without closing a hazard.
//!
//! The admission predicate is monotone in the proven set, so the kernel's
//! iterate-until-stable growth ([`axle_sema_kernel::dataflow::grow_fixpoint`]) converges
//! to a set independent of candidate order. A function's verdict reaches the optimiser
//! as an LLVM attribute only when it is not the [`TerminationInfo::default`] — the safe
//! floor.

mod call_edges;
mod counted_for;
mod loop_class;
mod walker;

use std::collections::{HashMap, HashSet};

use axle_hir::analysis::TerminationInfo;
use axle_hir::visitor::HirVisit;
use axle_hir::{FunctionId, HirFunction, HirProgram, TypeId};

use axle_hir_facts::call::resolve::CtorIndex;
use axle_sema_kernel::dataflow;

use call_edges::build_dtor_lookup;
use counted_for::collect_addr_taken;
use walker::TerminationWalker;

pub(crate) fn compute(program: &mut HirProgram) {
    let ctors = CtorIndex::build(program);
    let dtor_lookup = build_dtor_lookup(program);
    let locals: Vec<(FunctionId, LocalTermination)> = program
        .iter_user_functions()
        .map(|f| (f.id, classify_local(program, &ctors, &dtor_lookup, f)))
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
struct LocalTermination {
    /// The body contains a loop of any kind — it may not terminate.
    has_loop: bool,
    /// The body contains a loop whose forward progress is unproven.
    has_unproven_loop: bool,
    /// A call appears inside some loop body or header.
    call_in_loop: bool,
    /// A call whose target does not resolve to a user function: no body
    /// to prove, so it may never return.
    has_opaque_call: bool,
    /// The user callees called anywhere in the body.
    callees: HashSet<FunctionId>,
}

impl LocalTermination {
    /// `true` when every call this body issues reaches a callee already
    /// proven to return. `proven` is keyed by raw `FunctionId.0`, the same
    /// space the fixpoint carries and `callees` is compared against.
    fn callees_return(&self, proven: &HashSet<u32>) -> bool {
        !self.has_opaque_call && self.callees.iter().all(|c| proven.contains(&c.0))
    }

    /// Project the local facts onto the two attribute-bearing flags,
    /// against a settled `will_return` fixpoint.
    fn info(&self, proven: &HashSet<u32>) -> TerminationInfo {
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
/// candidate order. Returned ids are raw `FunctionId.0`, the space `callees`
/// and [`LocalTermination::info`] read against.
fn will_return_fixpoint(
    locals: &[(FunctionId, LocalTermination)],
    natives: HashSet<FunctionId>,
) -> HashSet<u32> {
    // Recover a candidate's per-function facts from the bare id the kernel
    // hands the predicate. Only user functions have a `LocalTermination`;
    // a native id resolves to `None` and is admitted on that absence.
    let by_id: HashMap<u32, &LocalTermination> = locals.iter().map(|(id, l)| (id.0, l)).collect();
    let candidates: Vec<u32> = natives
        .iter()
        .map(|id| id.0)
        .chain(locals.iter().map(|(id, _)| id.0))
        .collect();

    dataflow::grow_fixpoint(&candidates, |id, proven| match by_id.get(&id) {
        Some(l) => !l.has_loop && l.callees_return(proven),
        None => true,
    })
}

fn classify_local(
    program: &HirProgram,
    ctors: &CtorIndex,
    dtor_lookup: &HashMap<TypeId, FunctionId>,
    f: &HirFunction,
) -> LocalTermination {
    let addr_taken = collect_addr_taken(&f.body);
    let mut walker = TerminationWalker {
        program,
        ctors,
        dtor_lookup,
        addr_taken: &addr_taken,
        local: LocalTermination::default(),
        loop_depth: 0,
    };
    walker.visit_block(&f.body);
    walker.local
}

#[cfg(test)]
mod tests;
