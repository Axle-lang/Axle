//! The per-function walk that collects the call edges the fixpoint consumes.
//!
//! Role: descend one function body and turn every reachable call — a named
//! callee, an allocation's constructor, a `super(...)` base ctor, and the
//! `<class>::__dtor` a compiler-inserted teardown runs — into a [`CallEdge`]
//! that reaches [`LocalTermination`]. A loop is recorded as it is entered, so a
//! call at depth > 0 is legible as *inside a loop*.
//!
//! Entry invariant: `addr_taken` has already been collected over the same body
//! (the loop classifier reads it).
//!
//! Exit invariant: `local` carries every hazard the body exposes, and nothing
//! in it grants a proof — a miss is read as opaque by
//! `LocalTermination::callees_return`, so the failure mode of a missed edge is
//! a lost `will_return`, never a silent miscompile.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::verdict::{ArrayElementCleanup, ReleaseShape};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::query::destructors::DtorIndex;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::call::edge::CallEdge;
use axle_sema_facts::call::resolve::{resolve_target, CtorIndex};
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::place::addr_taken::AddressTaken;

use super::compute::LocalTermination;
use super::loop_class::{loop_class, LoopClass};

pub(super) struct TerminationWalker<'a> {
    /// The whole program: an expression's allocation type and a teardown's
    /// class both resolve against its tables, which is what makes this pass
    /// whole-program rather than per-function.
    pub(super) program: &'a HirProgram,
    /// The shared class → constructor index, so an allocation edge and a
    /// `Constructor` target resolve here exactly as they do for every other
    /// interprocedural pass.
    pub(super) ctors: &'a CtorIndex,
    /// What tearing each class down runs, for the compiler-inserted
    /// destructor edges (`StackDtor` / `DropOwnedObject` / `DtorThenFree`
    /// element walks / `DropEnumPayload` owning fields).
    pub(super) destructors: &'a DtorIndex,
    /// The bodies a call through a trait-typed receiver can run, so a trait
    /// call is an edge per declarer rather than an unknown callee.
    pub(super) trait_rows: &'a TraitRows,
    pub(super) addr_taken: &'a AddressTaken,
    pub(super) local: LocalTermination,
    /// Nesting depth of the loops currently being descended (0 outside any
    /// loop). A call reached at depth > 0 sits inside a loop body.
    pub(super) loop_depth: u32,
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
    /// silent grant. `class` is the type of the owner, and the object may be a
    /// subclass of it.
    fn record_dtor_edge(&mut self, class: TypeId) {
        self.record_edge(self.destructors.of_object(class));
    }

    /// Record what giving a `Shared<T>` reference back may run: whether it is the
    /// last one is decided at run time, so the destructor always counts. A class
    /// that registers none has nothing to run.
    fn record_last_drop(&mut self, class: Option<TypeId>) {
        if let Some(teardown) = class.and_then(|class| self.destructors.of_object(class)) {
            self.record_edge(Some(teardown));
        }
    }

    /// Record every destructor edge a `DropEnumPayload` runs, whichever variant the
    /// value holds. An enum without a teardown is one nothing was concluded of,
    /// and the edge is opaque.
    fn record_enum_dtor_edges(&mut self, enum_ty: TypeId) {
        let Some(teardown) = self.program.enum_teardowns.get(&enum_ty) else {
            return self.record_edge(None);
        };
        for shape in teardown.shapes() {
            self.record_shape_dtor_edges(shape);
        }
    }

    /// Record the destructor edges the release of one owned value runs.
    fn record_shape_dtor_edges(&mut self, shape: &ReleaseShape) {
        match shape {
            ReleaseShape::Object(Some(class)) | ReleaseShape::Value(class) => {
                self.record_dtor_edge(*class)
            }
            ReleaseShape::Shared(class) => self.record_last_drop(*class),
            ReleaseShape::Array(slots) => self.record_element_dtor_edges(slots),
            ReleaseShape::Enum(inner) => self.record_enum_dtor_edges(*inner),
            ReleaseShape::String | ReleaseShape::Object(None) | ReleaseShape::Weak => {}
        }
    }

    /// Record the destructor edge of every concrete type a `Trait`
    /// teardown can reach. The set is the analysis' declarer closure, so
    /// this pass sees exactly the bodies codegen's `switch` arms call.
    fn record_trait_dtor_edges(&mut self, trait_id: TypeId) {
        let classes = self.program.trait_impl_closure(trait_id);
        for class in classes {
            self.record_dtor_edge(class);
        }
    }

    /// Record the destructor edges a per-slot array cleanup can run: one
    /// concrete class, or every declarer of a trait.
    fn record_element_dtor_edges(&mut self, cleanup: &ArrayElementCleanup) {
        match cleanup {
            ArrayElementCleanup::DtorThenFree(class) | ArrayElementCleanup::ValueDtor(class) => {
                self.record_dtor_edge(*class)
            }
            ArrayElementCleanup::TraitObject(trait_id) => self.record_trait_dtor_edges(*trait_id),
            ArrayElementCleanup::RefcountDec(class, _) => self.record_last_drop(*class),
            ArrayElementCleanup::None
            | ArrayElementCleanup::WeakDec
            | ArrayElementCleanup::FreeString
            | ArrayElementCleanup::FreeBuffer => {}
        }
    }

    /// Route the call edges carried by a statement *payload* — a
    /// `super(...)` base ctor and the `<class>::__dtor` a compiler-inserted
    /// teardown runs — through `record_edge`. Kept as a chain of narrow
    /// `if let`s (never a full `match &stmt.kind`) so it stays a targeted
    /// edge router, not a re-rolled statement walk that the watchdog forbids.
    ///
    /// The base-ctor edge is read here **and** by the shared call graph
    /// (`axle_sema_facts::call::from_hir`), which this pass does not consume:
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
    /// wrongly keep the caller's `will_return`. [`loop_class`] does NOT cover
    /// this (it classifies loop-ness, not dtor edges). When adding a teardown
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
            self.record_edge(self.destructors.of_exactly(*class));
        }
        if let HirStmtKind::DropOwnedObject {
            class_id: Some(class),
            ..
        } = kind
        {
            self.record_dtor_edge(*class);
        }
        if let HirStmtKind::DropTraitObject { trait_id, .. } = kind {
            self.record_trait_dtor_edges(*trait_id);
        }
        if let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = kind
        {
            self.record_element_dtor_edges(element_cleanup);
        }
        if let HirStmtKind::ReclaimSlot { cleanup, .. } = kind {
            self.record_element_dtor_edges(cleanup);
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
            // cross-module import, a missed resolution. Any body could sit behind
            // them, so the caller forfeits its proof — hence ctor is consulted first.
            CallEdge::UnresolvedBody
            | CallEdge::UnresolvedCtor { .. }
            | CallEdge::Opaque { .. } => self.record_edge(None),

            CallEdge::TraitSlot {
                trait_id,
                method_index,
            } => self.record_trait_slot(trait_id, method_index),
        }
    }

    /// Record a call through a trait-typed receiver as one edge per
    /// declarer: the dispatch `switch` is closed over exactly those rows, so
    /// the call returns when each of them does. A slot whose rows are not known
    /// whole stays opaque, the direction that denies the proof.
    fn record_trait_slot(&mut self, trait_id: TypeId, method_index: TraitMethodIndex) {
        match self.trait_rows.bodies(trait_id, method_index) {
            Some(bodies) => {
                for body in bodies {
                    self.record_edge(Some(body));
                }
            }
            None => self.record_edge(None),
        }
    }
}

impl HirVisit for TerminationWalker<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Call edges the expression walk never sees, being statement payloads: a
        // `super(...)` base ctor and the `<class>::__dtor` a teardown runs. Each
        // is routed through `record_edge`, so a non-returning one denies the
        // function's proof; `loop_class` stays the exhaustiveness tripwire.
        self.record_stmt_call_edges(&stmt.kind);
        // Descend through the canonical walker so a nested loop (e.g. `while (true)`
        // inside an otherwise-bounded `for`) is seen too. Track loop nesting so a call
        // anywhere inside a loop body or header is seen as a progress hazard.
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
        // `new Foo(args)` lowers to an allocation carrying an implicit ctor edge:
        // resolve `Foo::__ctor` through the class → ctor index and feed it to the
        // fixpoint. A miss is opaque — the conservative direction.
        if let Some(ty) = expr.allocation_ctor_type() {
            self.record_edge(self.ctors.get(ty));
        }
        if let HirExprKind::Call(c) = &expr.kind {
            self.record_call(&c.target);
        }
        if let HirExprKind::RefcountDec { class_id, .. } = &expr.kind {
            self.record_last_drop(*class_id);
        }
        // Recurse into every operand-bearing variant (Field / Index / StructInit /
        // ArrayInit / Cast / NullCoalesce / …) so a call buried in `a[f()]` or
        // `MyStruct { x: f() }` is seen; missing it would wrongly prove `will_return`.
        walk_hir_expr(self, expr);
    }
}
