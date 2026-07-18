//! Per-function termination / forward-progress analysis.
//!
//! Targets `willreturn` / `mustprogress`. Populates
//! [`HirProgram::termination`] with a [`TerminationInfo`] per function so
//! codegen can attach the matching LLVM attribute.
//!
//! Entry: a whole [`HirProgram`] — the analysis is **whole-program**, not
//! per-function, because a caller returns only if its callees do. Exit:
//! one [`TerminationInfo`] per non-default user function.
//!
//! ## The two proofs
//!
//! Both are one-sided: a `false` only forfeits an optimisation, a `true`
//! is a claim the optimiser is entitled to act on destructively.
//!
//! * `will_return` — the body has **no loop of any kind** (any loop is
//!   potentially infinite without a trip-count proof) **and every call it
//!   issues reaches a callee already proven to return**.
//! * `must_progress` — every loop in the body is a **proven-bounded
//!   counted `for`** (see [`counted_for`]), no call appears inside a loop,
//!   and every call it issues reaches a callee proven to return.
//!   `must_progress` is allowed to exceed `will_return`: a bounded counted
//!   loop makes forward progress even though the function is not proven to
//!   return.
//!
//! The in-loop-call clause is load-bearing independently of the callee
//! gate: a callee proven to *return* still might not return *promptly*,
//! and a bounded loop whose body calls anything is not the vectorisable
//! shape the attribute exists to serve — so the loss costs nothing.
//!
//! ## Why the callee gate exists
//!
//! `willreturn` on a function that never returns is a miscompile, not a
//! missed optimisation: LLVM deletes the "dead" call, or — once the
//! always-inliner has pulled a callee's infinite loop into the caller —
//! deletes the loop and falls through to `unreachable`. Two shapes reach
//! it, and both are closed by requiring every callee to be proven:
//!
//!   * **mutual recursion** — `a() → b() → a()` is loop-free and
//!     self-call-free in each body, so a purely local proof stamps both.
//!   * **an acyclic call to a non-returning callee** — `a()` calls a
//!     `spin()` that loops forever; `a` is loop-free, so a local proof
//!     stamps it.
//!
//! [`will_return_fixpoint`] closes both at once: a *least* fixpoint over
//! the direct-call graph proves a function only once all its callees are
//! proven, so no member of a call cycle can ever enter the set and no
//! caller can outrun a callee it cannot prove.
//!
//! ## What a call target contributes
//!
//! The hazard lives in Axle bodies — those are what recurse and what spin.
//! A target is therefore classified by whether this pass can see a body
//! for it, not merely by whether it resolves:
//!
//!   * a **user function** is proven only when the fixpoint proves it;
//!   * a **leaf with no Axle body** — a `native` C-ABI declaration or a
//!     compiler intrinsic — is assumed to return. Both are leaves the
//!     compiler ships and controls (`axle_runtime` / `axle_stdlib`
//!     natives, `Builtin` / `VectorBuiltin` intrinsics); none loops
//!     forever, and a genuinely diverging one carries `noreturn` instead.
//!     Denying the proof here would forfeit `willreturn` on essentially
//!     every function in a real program (anything that transitively
//!     reaches `Console::println`) while closing no reachable hazard;
//!   * an **unknown target** — a vtable slot, a function pointer, a
//!     cross-module import, or a `new Foo()` constructor edge — could
//!     reach any body at all, so it denies both proofs.
//!
//! Compiler-inserted destructor edges (`StackDtor` / `DropOwnedObject` /
//! a `FreeArray` element walk) are not modelled as calls: they run
//! user-authored `__dtor` bodies that this pass does not trace, so a
//! destructor that never returns would escape the gate. Reachable only by
//! writing an infinite loop in a destructor.

mod counted_for;

use std::collections::{HashMap, HashSet};

use axle_hir::analysis::TerminationInfo;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
};

use counted_for::{collect_addr_taken, is_bounded_counted_for, Root};

pub(crate) fn compute(program: &mut HirProgram) {
    let locals: Vec<(FunctionId, LocalTermination)> = program
        .iter_user_functions()
        .map(|f| (f.id, classify_local(program, f)))
        .collect();
    // A `native` declaration has no Axle body to walk. It is a C-ABI leaf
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

    axle_sema_kernel::dataflow::grow_fixpoint(&candidates, |id, proven| match by_id.get(&id) {
        Some(l) => !l.has_loop && l.callees_return(proven),
        None => true,
    })
}

fn classify_local(program: &HirProgram, f: &HirFunction) -> LocalTermination {
    let addr_taken = collect_addr_taken(&f.body);
    let mut walker = TerminationWalker {
        program,
        addr_taken: &addr_taken,
        local: LocalTermination::default(),
        loop_depth: 0,
    };
    walker.visit_block(&f.body);
    walker.local
}

struct TerminationWalker<'a> {
    program: &'a HirProgram,
    addr_taken: &'a HashSet<Root>,
    local: LocalTermination,
    /// Nesting depth of the loops currently being descended (0 outside any
    /// loop). A call reached at depth > 0 sits inside a loop body.
    loop_depth: u32,
}

/// How one statement kind bears on the forward-progress proof.
#[derive(PartialEq, Eq, Clone, Copy)]
enum LoopClass {
    /// Not itself a loop. It may still *contain* one — the descent
    /// classifies the nested statement on its own.
    NotALoop,
    /// A loop whose forward progress this pass cannot prove.
    Unproven,
    /// A loop proven to make forward progress (a bounded counted `for`).
    Proven,
}

/// Classify one statement kind for the forward-progress proof.
///
/// Exhaustive by construction (CONV-003 / CONV-028): a new
/// [`HirStmtKind`] breaks this build instead of being silently read as
/// [`LoopClass::NotALoop`]. That silent default is the dangerous one — it
/// leaves `must_progress` true and lets LLVM delete a genuinely infinite
/// loop. The conservative answer for any new statement that can spin (a
/// loop, a backward jump, a retry) is [`LoopClass::Unproven`]: it costs an
/// optimisation and nothing else.
///
/// The compiler-inserted array statements (`FreeArray` / `DropArray` /
/// `ReclaimSlot` / `ArrayFill` / `ArrayCopy` / `ArrayMove`) classify as
/// `NotALoop`: the per-element walk codegen emits for them is a counted
/// loop over a length read at the loop head, so it always progresses.
fn loop_class(kind: &HirStmtKind, addr_taken: &HashSet<Root>) -> LoopClass {
    match kind {
        HirStmtKind::ForLoop(fl) => match is_bounded_counted_for(fl, addr_taken) {
            true => LoopClass::Proven,
            false => LoopClass::Unproven,
        },
        HirStmtKind::While(_) | HirStmtKind::DoWhile(_) | HirStmtKind::ForOf(_) => {
            LoopClass::Unproven
        }
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::If(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => LoopClass::NotALoop,
    }
}

impl TerminationWalker<'_> {
    /// Record one resolved call edge: a known callee joins `callees` (the
    /// fixpoint decides it), an unresolved one is opaque.
    fn record_edge(&mut self, callee: Option<FunctionId>) {
        match callee {
            Some(fid) => {
                self.local.callees.insert(fid);
            }
            None => self.local.has_opaque_call = true,
        }
        if self.loop_depth > 0 {
            self.local.call_in_loop = true;
        }
    }

    /// Record one call site, classified by whether a body is reachable
    /// for its target. Exhaustive over [`HirCallTarget`] so a new target
    /// kind must be classified rather than silently assumed harmless.
    fn record_call(&mut self, target: &HirCallTarget) {
        match target {
            // Intrinsic leaves: a pure computation lowered inline. No
            // body, and no way to spin.
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => {
                if self.loop_depth > 0 {
                    self.local.call_in_loop = true;
                }
            }
            // A named function or a statically-resolved method: the
            // callee id feeds the fixpoint (a `native` one is seeded
            // proven by `compute`).
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
                self.record_edge(self.program.resolve_call_fid(target))
            }
            // Unknown targets: a vtable slot, a function pointer, a
            // cross-module import, a constructor edge. Any body at all
            // could sit behind them.
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => self.record_edge(None),
        }
    }
}

impl HirVisit for TerminationWalker<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A `super(...)` runs the base constructor — a real call edge the
        // expression walk never sees, since it is a statement payload.
        if let HirStmtKind::SuperCall(sc) = &stmt.kind {
            self.record_edge(sc.base_ctor);
        }
        // Descend through the canonical walker so a nested loop (e.g. a
        // `while (true)` inside an otherwise-bounded `for`) is seen too —
        // it flips `has_unproven_loop` and the whole function stays safe.
        // Track loop nesting so a call anywhere inside a loop body (or its
        // header) is seen as a progress hazard.
        let class = loop_class(&stmt.kind, self.addr_taken);
        if class == LoopClass::NotALoop {
            walk_hir_stmt(self, stmt);
            return;
        }
        self.local.has_loop = true;
        if class == LoopClass::Unproven {
            self.local.has_unproven_loop = true;
        }
        self.loop_depth += 1;
        walk_hir_stmt(self, stmt);
        self.loop_depth -= 1;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // `new Foo(args)` lowers to an allocation expression carrying an
        // implicit constructor edge. Resolving it needs a class → ctor
        // lookup this pass does not build, so it counts as opaque — the
        // constructor could loop forever.
        if expr.allocation_ctor_type().is_some() {
            self.local.has_opaque_call = true;
        }
        if let HirExprKind::Call(c) = &expr.kind {
            self.record_call(&c.target);
        }
        // Recurse into every operand-bearing variant (Field / Index /
        // StructInit / ArrayInit / Cast / NullCoalesce / …) so a call
        // buried in `a[f()]` or `MyStruct { x: f() }` is still seen —
        // missing it would wrongly stamp `willreturn` on a caller whose
        // callee never returns.
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests;
