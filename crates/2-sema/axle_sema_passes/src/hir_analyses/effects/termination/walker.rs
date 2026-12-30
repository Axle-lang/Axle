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
//! Exit invariant: `local` carries every hazard the body exposes. A callee
//! nobody can name is recorded as opaque and costs the function its
//! `will_return`. A teardown is recorded through [`ReleasedBodies`], which names
//! every `drop()` it may run; a type with none adds no edge, since it runs nothing.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::call::edge::CallEdge;
use axle_sema_facts::call::released::ReleasedBodies;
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
    /// The destructors a compiler-inserted release may run.
    pub(super) released: ReleasedBodies<'a>,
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

    /// Route the call edges a statement carries outside its operands: the base
    /// constructor a `super(...)` runs, and the destructors a release may run.
    ///
    /// A base constructor nothing resolved is opaque, codegen being able to emit
    /// the call through its own index.
    fn record_stmt_call_edges(&mut self, kind: &HirStmtKind) {
        if let HirStmtKind::SuperCall(sc) = kind {
            self.record_edge(sc.base_ctor);
        }
        for destructor in self.released.of_stmt(kind) {
            self.record_edge(Some(destructor));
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
        if let Some(destructor) = self.released.of_expr(&expr.kind) {
            self.record_edge(Some(destructor));
        }
        // Recurse into every operand-bearing variant (Field / Index / StructInit /
        // ArrayInit / Cast / NullCoalesce / …) so a call buried in `a[f()]` or
        // `MyStruct { x: f() }` is seen; missing it would wrongly prove `will_return`.
        walk_hir_expr(self, expr);
    }
}
