//! Post-promotion recording of fully-arena owned containers.
//!
//! After [`crate::hir_passes::escape::arena::promote::ArenaPromoter`] runs, an inlined owned container
//! (`ctor_inline` spliced its ctor body at the `let` site) whose **every**
//! owned-heap field became `ArenaAlloc` is recorded in
//! [`axle_hir::HirProgram::arena_container_bindings`]. That record is the
//! single atomic signal `drop_insertion` reads to elide the container's
//! destructor: promotion of every child ⟺ the `StackDtor` is dropped, so
//! no `libc::free` ever reaches an arena child. If any owned field stayed
//! heap, the container is **not** recorded — its dtor still runs and frees
//! the heap children, exactly as before.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirTypeDef,
    LocalId, TypeId,
};
use std::collections::{HashMap, HashSet};

/// Record every inlined container in `block` whose owned-heap graph is now
/// entirely arena-allocated. See the module docs for the invariant.
pub(super) fn record_container_bindings(
    fid: FunctionId,
    block: &HirBlock,
    inlined_ctor_sites: &HashSet<HirNodeId>,
    types: &[(TypeId, HirTypeDef)],
    bindings: &mut HashSet<(FunctionId, LocalId)>,
) {
    let mut scan = Scan {
        sites: inlined_ctor_sites,
        container_class: HashMap::new(),
        field_is_arena: HashMap::new(),
    };
    scan.visit_block(block);

    for (local, class) in &scan.container_class {
        let owned = crate::hir_passes::escape::arena::owned_heap_field_indices(types, *class);
        if owned.is_empty() {
            continue;
        }
        // All-or-nothing: every owned-heap field must be arena.
        let all_arena = owned
            .iter()
            .all(|i| scan.field_is_arena.get(&(*local, *i)) == Some(&true));
        if all_arena {
            bindings.insert((fid, LocalId::new(*local)));
        }
    }
}

/// One body walk collecting the two facts: each inlined container local's
/// class, and whether each `local.field` store holds an `ArenaAlloc`.
struct Scan<'a> {
    sites: &'a HashSet<HirNodeId>,
    container_class: HashMap<u32, TypeId>,
    field_is_arena: HashMap<(u32, u32), bool>,
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &s.kind {
            if let Some(init) = &d.init {
                if self.sites.contains(&init.id) {
                    if let Some(ty) = alloc_class(init) {
                        self.container_class.insert(d.local.0, ty);
                    }
                }
            }
        }
        walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let axle_hir::HirLValue::Field {
                receiver, index, ..
            } = &a.target
            {
                if let HirExprKind::Local(id) = &receiver.kind {
                    let is_arena = matches!(a.value.kind, HirExprKind::ArenaAlloc(_));
                    // A field with any non-arena store is not fully promoted;
                    // `false` must win over a later `true`, so only upgrade a
                    // missing entry or keep an existing `false`.
                    self.field_is_arena
                        .entry((id.0, *index))
                        .and_modify(|v| *v = *v && is_arena)
                        .or_insert(is_arena);
                }
            }
        }
        axle_hir::visitor::walk_hir_expr(self, e);
    }
}

/// The class id an allocation node constructs (`StackAlloc` / `HeapAlloc`
/// / `ArenaAlloc`), or `None` if `init` is not an allocation.
fn alloc_class(init: &HirExpr) -> Option<TypeId> {
    match &init.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => Some(a.ty),
        HirExprKind::ArenaAlloc(a) => Some(a.ty),
        _ => None,
    }
}
