//! Per-function termination / forward-progress analysis.
//!
//! Targets `mustprogress`; `will_return` is its callee gate and never LLVM's
//! `willreturn`, which a trap-ending path would violate
//! ([`TerminationInfo`]). Populates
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
//! A return claim for a function that never returns is a miscompile once an
//! attribute rests on it, not a missed optimisation: LLVM deletes the "dead" call, or — once the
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
//!   * a **leaf with no Axle body** — an `extern "C"` C-ABI declaration or a
//!     compiler intrinsic — is assumed to return. Both are leaves the
//!     compiler ships and controls (`axle_runtime` / `axle_stdlib`
//!     natives, `Builtin` / `VectorBuiltin` intrinsics); none loops
//!     forever, and a genuinely diverging one carries `noreturn` instead.
//!     Denying the proof here would forfeit the proof on essentially
//!     every function in a real program (anything that transitively
//!     reaches `Console::println`) while closing no reachable hazard;
//!   * an **unknown target** — a vtable slot, a function pointer, or a
//!     cross-module import — could reach any body at all, so it denies
//!     both proofs.
//!
//! ## Implicit call edges the expression walk never sees
//!
//! Two families of call edge are inserted by sema/codegen rather than
//! written as a `Call` node, so the expression walk would miss them and a
//! non-returning callee behind them would escape the gate:
//!
//!   * a **constructor edge** — `new Foo()` lowers to an allocation
//!     expression, and a `super(...)` to a statement; both run a real ctor
//!     body. The allocation's `Foo::__ctor` and the base ctor are resolved
//!     against the shared class → ctor index and fed
//!     to the fixpoint like any other callee — so a program that only
//!     *allocates* keeps its proof, instead of forfeiting it to an opaque
//!     edge.
//!   * a **destructor edge** — `StackDtor` / `DropOwnedObject` / a
//!     `FreeArray` (or `ReclaimSlot`) `DtorThenFree` element walk / a
//!     `DropEnumPayload` owning-object field each emit a direct
//!     `<class>::__dtor(ptr)` call to a user-authored body. They are
//!     resolved against a class → dtor index and fed to the fixpoint the
//!     same way, so a destructor that never returns denies its enclosing
//!     function's proof rather than escaping it.
//!
//! Both resolve through the shared [`TerminationWalker::record_edge`]: a
//! hit contributes a callee the fixpoint must prove, a miss is treated as
//! opaque (the conservative direction — an unresolved teardown edge denies
//! the proof, never grants it).

mod call_edges;
mod counted_for;
mod loop_class;

use std::collections::{HashMap, HashSet};

use axle_hir::analysis::TerminationInfo;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArrayElementCleanup, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram,
    HirStmt, HirStmtKind, HirTypeDef, TypeId,
};

use axle_hir_facts::call::edge::CallEdge;
use axle_hir_facts::call::resolve::{resolve_target, CtorIndex};
use axle_sema_kernel::dataflow;

use call_edges::{build_dtor_lookup, owning_object_class};
use counted_for::{collect_addr_taken, Root};
use loop_class::{loop_class, LoopClass};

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

struct TerminationWalker<'a> {
    program: &'a HirProgram,
    /// Class `TypeId` → ctor `FunctionId`, for `new Foo()` allocation and
    /// The shared class → constructor index, so an allocation edge and a
    /// `Constructor` target resolve here exactly as they do for every other
    /// interprocedural pass.
    ctors: &'a CtorIndex,
    /// Class `TypeId` → dtor `FunctionId`, for the compiler-inserted
    /// destructor edges (`StackDtor` / `DropOwnedObject` / `DtorThenFree`
    /// element walks / `DropEnumPayload` owning fields).
    dtor_lookup: &'a HashMap<TypeId, FunctionId>,
    addr_taken: &'a HashSet<Root>,
    local: LocalTermination,
    /// Nesting depth of the loops currently being descended (0 outside any
    /// loop). A call reached at depth > 0 sits inside a loop body.
    loop_depth: u32,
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

    /// Record the destructor edge of a compiler-inserted teardown: the
    /// `<class>::__dtor(ptr)` call codegen emits for it runs a user body
    /// this pass must gate on. Resolved through the same [`Self::record_edge`]
    /// as any call — a hit feeds the fixpoint, a miss is opaque. A miss
    /// means the class the teardown names has no registered dtor in the
    /// index: the conservative reading is opaque (deny the proof), never a
    /// silent grant.
    fn record_dtor_edge(&mut self, class: TypeId) {
        self.record_edge(self.dtor_lookup.get(&class).copied());
    }

    /// Record every destructor edge a `DropEnumPayload` runs: codegen walks
    /// the enum's variants and, for each owning-object payload field
    /// (`HeapOwned<User>`), emits that class's `__dtor`. Mirrors codegen's
    /// `EnumPayloadDrop::Object` arm in `stmt::drop_enum` so the two agree on
    /// which fields carry a destructor.
    fn record_enum_dtor_edges(&mut self, enum_ty: TypeId) {
        let classes: Vec<TypeId> = match self.program.type_def(enum_ty) {
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .flat_map(|v| v.fields.iter())
                .filter_map(owning_object_class)
                .collect(),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => Vec::new(),
        };
        for class in classes {
            self.record_dtor_edge(class);
        }
    }

    /// Route the call edges carried by a statement *payload* — a
    /// `super(...)` base ctor and the `<class>::__dtor` a compiler-inserted
    /// teardown runs — through `record_edge`. Kept as a chain of narrow
    /// `if let`s (never a full `match &stmt.kind`) so it stays a targeted
    /// edge router, not a re-rolled statement walk that the watchdog forbids.
    ///
    /// The base-ctor edge is read here **and** by the shared call graph
    /// (`axle_hir_facts::call::from_hir`), which this pass does not consume:
    /// it walks the body itself because it needs the dtor edges beside the
    /// call edges. Both read `base_ctor`, and both widen on a `None` — this
    /// pass through `record_edge`'s opaque-call flag, the graph through
    /// `CallEdge::Opaque` — because codegen resolves an unnamed base ctor
    /// through its own index and can still emit the call.
    ///
    /// LIMITATION, stated plainly: this is **not** compiler-exhaustive. A new
    /// `HirStmtKind` that emits a compiler-inserted `<class>::__dtor` (a new
    /// teardown / drop variant) will not break this build and its dtor edge
    /// would escape the termination gate — a spinning dtor behind it could then
    /// wrongly keep the caller's `will_return`. `loop_class` does NOT cover this
    /// (it classifies loop-ness, not dtor edges). When adding a teardown
    /// statement kind, register its dtor edge here. The dual guard is the
    /// conservative default everywhere else in this pass: an *unresolved* edge
    /// denies the proof, so the failure mode of a missed edge is a lost
    /// `will_return`, not a silent miscompile — except for this exact
    /// spinning-dtor corner, which is why the reminder lives here.
    fn record_stmt_call_edges(&mut self, kind: &HirStmtKind) {
        if let HirStmtKind::SuperCall(sc) = kind {
            self.record_edge(sc.base_ctor);
        }
        if let HirStmtKind::StackDtor { class, .. } = kind {
            self.record_dtor_edge(*class);
        }
        if let HirStmtKind::DropOwnedObject {
            class_id: Some(class),
            ..
        } = kind
        {
            self.record_dtor_edge(*class);
        }
        if let HirStmtKind::FreeArray {
            element_cleanup: ArrayElementCleanup::DtorThenFree(class),
            ..
        } = kind
        {
            self.record_dtor_edge(*class);
        }
        if let HirStmtKind::ReclaimSlot {
            cleanup: ArrayElementCleanup::DtorThenFree(class),
            ..
        } = kind
        {
            self.record_dtor_edge(*class);
        }
        if let HirStmtKind::DropEnumPayload { enum_ty, .. } = kind {
            self.record_enum_dtor_edges(*enum_ty);
        }
    }

    /// Record one call site, classified by whether a body is reachable
    /// for its target. Exhaustive over [`HirCallTarget`] so a new target
    /// kind must be classified rather than silently assumed harmless.
    fn record_call(&mut self, target: &HirCallTarget) {
        match resolve_target(self.program, self.ctors, target) {
            // An intrinsic is a pure computation lowered inline: no body, and
            // no way to spin. It is not an edge — but a call inside a loop is
            // still what disqualifies `must_progress`, whatever it calls.
            CallEdge::Intrinsic => {
                if self.loop_depth > 0 {
                    self.local.call_in_loop = true;
                }
            }
            // A named function, a statically-resolved method, or a constructor
            // the class index placed: the callee id feeds the fixpoint (an
            // `extern "C"` one is seeded proven by `compute`).
            CallEdge::Body(fid) | CallEdge::Ctor(fid) => self.record_edge(Some(fid)),
            // Nothing this pass can prove: a vtable slot, a function pointer, a
            // cross-module import, a resolution that missed. Any body at all
            // could sit behind them, so the caller forfeits its proof — and a
            // constructor miss is the one that would otherwise cost an
            // allocating caller its `will_return` for nothing, which is why
            // the ctor index is consulted before this arm rather than after.
            CallEdge::UnresolvedBody
            | CallEdge::UnresolvedCtor { .. }
            | CallEdge::TraitSlot { .. }
            | CallEdge::Opaque => self.record_edge(None),
        }
    }
}

impl HirVisit for TerminationWalker<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Call edges the expression walk never sees, because they are
        // statement payloads: a `super(...)` base ctor, and the
        // `<class>::__dtor` a compiler-inserted teardown runs. Each is
        // routed through `record_edge` so a non-returning base ctor or
        // destructor denies the enclosing function's proof. `loop_class`
        // stays the exhaustiveness tripwire (a new `HirStmtKind` breaks its
        // build), so a future teardown statement can't be silently missed
        // here.
        self.record_stmt_call_edges(&stmt.kind);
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
        // implicit constructor edge. Resolve `Foo::__ctor` against the
        // class → ctor index and feed it to the fixpoint like any callee;
        // a miss (no registered ctor) is opaque — the conservative
        // direction. Without this an allocating function forfeits its proof
        // to a phantom opaque call.
        if let Some(ty) = expr.allocation_ctor_type() {
            self.record_edge(self.ctors.get(ty));
        }
        if let HirExprKind::Call(c) = &expr.kind {
            self.record_call(&c.target);
        }
        // Recurse into every operand-bearing variant (Field / Index /
        // StructInit / ArrayInit / Cast / NullCoalesce / …) so a call
        // buried in `a[f()]` or `MyStruct { x: f() }` is still seen —
        // missing it would wrongly prove `will_return` for a caller whose
        // callee never returns.
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests;
