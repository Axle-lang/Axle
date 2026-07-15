//! The `escaping` seed sources — every `Spawn` site and every
//! `native`-bodied function's signature — plus the class-field-graph
//! closure that propagates a seed through owned/shared fields. See
//! [`super`] for the algorithm overview.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, TypeId};

use crate::hir_analyses::thread_locality::{
    contains_shared_or_weak, peel_deep_class_id, type_field_types,
};
use crate::hir_shared::ownership_facts::OwnershipFacts;

/// Record `id` as escaping and, if newly discovered, push it onto the
/// field-graph worklist. The single mutator every seed / closure step
/// funnels through, so "escaping" and "reachable but not yet explored"
/// can never drift apart.
fn seed_class(
    id: TypeId,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    escaping.insert(id);
    if reachable.insert(id) {
        worklist.push(id);
    }
}

/// [`seed_class`] for a type annotation: no-op for a non-class shape.
fn seed_ty(
    ty: &HirType,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    if let Some(id) = peel_deep_class_id(ty) {
        seed_class(id, escaping, reachable, worklist);
    }
}

/// Seed every param / return / owning-class of `fid`'s signature — the
/// "what does this callee expose to the new thread" half of a spawn seed.
fn seed_from_function(
    program: &HirProgram,
    fid: FunctionId,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    let Some(f) = program.try_function(fid) else {
        return;
    };
    for p in &f.params {
        seed_ty(&p.ty, escaping, reachable, worklist);
    }
    seed_ty(&f.return_type, escaping, reachable, worklist);
    if let Some(class) = f.kind.class() {
        seed_class(class, escaping, reachable, worklist);
    }
}

/// Every `native`-bodied function is a thread channel this analysis cannot
/// see through (the runtime side may hand the value to an OS thread the
/// HIR has no view of) — conservatively escape its whole signature.
pub(super) fn seed_native_functions(
    program: &HirProgram,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    for f in &program.functions {
        if !f.is_native {
            continue;
        }
        for p in &f.params {
            seed_ty(&p.ty, escaping, reachable, worklist);
        }
        seed_ty(&f.return_type, escaping, reachable, worklist);
    }
}

/// Walk every function body for a `Spawn` node and seed its target's
/// signature plus the spawned argument's own static types.
pub(super) fn seed_spawn_sites(
    program: &HirProgram,
    ownership: &OwnershipFacts,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    let mut walker = SpawnWalker {
        program,
        ownership,
        escaping,
        reachable,
        worklist,
    };
    for f in &program.functions {
        walker.visit_block(&f.body);
    }
}

/// One body walk over every `Spawn` node — the only variant this analysis
/// needs a fresh HIR walk for (every other seed reads a table sema already
/// built). Mirrors `hir_analyses::address_taken`'s `SpawnScanner`.
struct SpawnWalker<'p> {
    program: &'p HirProgram,
    ownership: &'p OwnershipFacts,
    escaping: &'p mut HashSet<TypeId>,
    reachable: &'p mut HashSet<TypeId>,
    worklist: &'p mut Vec<TypeId>,
}

impl HirVisit for SpawnWalker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(inner) = &expr.kind {
            for arg in spawn_call_args(inner) {
                seed_ty(&arg.ty, self.escaping, self.reachable, self.worklist);
            }
            seed_spawn_target(
                self.program,
                self.ownership,
                inner,
                self.escaping,
                self.reachable,
                self.worklist,
            );
        }
        walk_hir_expr(self, expr);
    }
}

/// The argument list a `spawn` handed to its callee/allocation, or empty
/// for a shape sema's spawn checks (E0710-E0713) already excluded.
fn spawn_call_args(inner: &HirExpr) -> &[HirExpr] {
    match &inner.kind {
        HirExprKind::Call(call) => &call.args,
        HirExprKind::HeapAlloc(alloc)
        | HirExprKind::StackAlloc(alloc)
        | HirExprKind::SharedAlloc(alloc) => &alloc.args,
        _ => &[],
    }
}

/// Resolve `inner`'s call/allocation target and seed every concrete body's
/// signature — a direct `Function`/`Method` call (via
/// [`OwnershipFacts::resolve`]), a virtual/trait dispatch (every concrete
/// override in `trait_vtables`), an explicit `Constructor` target, or a
/// `spawn new Class(args)` allocation (recovered via
/// [`HirExpr::allocation_ctor_type`] — it lowers directly to a `HeapAlloc`,
/// never a `Call`).
fn seed_spawn_target(
    program: &HirProgram,
    ownership: &OwnershipFacts,
    inner: &HirExpr,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    if let HirExprKind::Call(call) = &inner.kind {
        match &call.target {
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                for ((iface, _class), row) in &program.trait_vtables {
                    if iface != trait_id {
                        continue;
                    }
                    if let Some(&fid) = row.get(*method_index as usize) {
                        seed_from_function(program, fid, escaping, reachable, worklist);
                    }
                }
            }
            HirCallTarget::Constructor(tid) => {
                if let Some(fid) = program.resolve_ctor_fid(*tid) {
                    seed_from_function(program, fid, escaping, reachable, worklist);
                }
            }
            _ => {
                if let Some(raw) = ownership.resolve(&call.target) {
                    seed_from_function(
                        program,
                        FunctionId::new(raw),
                        escaping,
                        reachable,
                        worklist,
                    );
                }
            }
        }
        return;
    }
    if let Some(ty) = inner.allocation_ctor_type() {
        if let Some(fid) = program.resolve_ctor_fid(ty) {
            seed_from_function(program, fid, escaping, reachable, worklist);
        }
    }
}

/// Bounded worklist closure over the class-field graph: pop a class, walk
/// its fields (including inherited ones via [`HirProgram::base_chain`]) and
/// enum-variant payloads, seeding any class reached and additionally
/// escaping a `Shared<D>` / `Weak<D>` field's `D`.
pub(super) fn close_over_field_graph(
    program: &HirProgram,
    escaping: &mut HashSet<TypeId>,
    reachable: &mut HashSet<TypeId>,
    worklist: &mut Vec<TypeId>,
) {
    while let Some(class_id) = worklist.pop() {
        for base in program.base_chain(class_id) {
            for ty in type_field_types(program.type_def(base)) {
                let Some(child) = peel_deep_class_id(ty) else {
                    continue;
                };
                if contains_shared_or_weak(ty) {
                    escaping.insert(child);
                }
                if reachable.insert(child) {
                    worklist.push(child);
                }
            }
        }
    }
}
