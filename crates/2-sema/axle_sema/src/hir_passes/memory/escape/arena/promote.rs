//! HIR rewriter — converts a `HirExprKind::HeapAlloc` whose id is
//! **not** in the frame-escape set to a `HirExprKind::ArenaAlloc`.

use std::collections::HashSet;
use std::mem;

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    ArenaId, Finalization, FunctionId, HirAllocStrategy, HirAllocation, HirArenaAllocation,
    HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, LocalId, TypeId,
};

use super::super::owned_util::ClassTeardowns;

/// What the arena owes the objects an allocation site's class holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SiteRole {
    /// An ordinary site.
    Plain,
    /// The site of an inlined container whose owned children the arena takes with
    /// it: promoted with nothing to register, because the rewind that reclaims it
    /// reclaims the children its destructor would have freed.
    HostsChildren,
}

/// Where the program releases the object a site allocates.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReleasePoint {
    /// At a scope exit: the rewind that closes the scope runs the same teardown
    /// at the same place, in the same reverse order.
    ScopeExit,
    /// Possibly at the store that supersedes it, before the scope closes.
    Overwrite,
}

pub(super) struct ArenaPromoter<'h> {
    pub(super) frame_escaped: HashSet<HirNodeId>,
    /// The sites whose object a reassignment may supersede
    /// ([`super::frame_escape::FrameEscape::released_at_overwrite`]).
    pub(super) released_at_overwrite: HashSet<HirNodeId>,
    pub(super) teardowns: &'h ClassTeardowns,
    pub(super) stdlib_handle_classes: &'h HashSet<TypeId>,
    /// The bindings the plan admitted as hosts. A binding is unique in its
    /// function, where the allocation node of a spliced container is not.
    pub(super) child_hosts: HashSet<LocalId>,
}

/// What the arena does about the teardown of a class it takes.
enum SiteTeardown {
    /// Nothing to register: the rewind reclaims everything the class owns.
    Nothing,
    /// The destructor the rewinding scope drains.
    Register(FunctionId),
    /// The class's teardown does something and no destructor is named, so
    /// nothing would run it: the site keeps the heap.
    KeepHeap,
}

impl ArenaPromoter<'_> {
    /// What a site of `class` owes the arena.
    ///
    /// A user `drop()` owed at an overwrite stays on the heap: the rewind would
    /// run it at the scope's end, after the objects released there and in the
    /// reverse order, so the program would observe its effects out of place. A
    /// synthesised field release has no effect to observe, and only its memory
    /// waits for the rewind.
    fn teardown_for(&self, class: TypeId, role: SiteRole, release: ReleasePoint) -> SiteTeardown {
        match self.teardowns.finalization_of(class) {
            Finalization::Trivial => SiteTeardown::Nothing,
            Finalization::UserEffecting if release == ReleasePoint::Overwrite => {
                SiteTeardown::KeepHeap
            }
            // The destructor of a container that hosts its children would free
            // them; the rewind already reclaims them.
            Finalization::FieldRelease if role == SiteRole::HostsChildren => SiteTeardown::Nothing,
            // A rewind runs nothing of its own, so a class whose teardown does
            // something registers its destructor at the site.
            Finalization::FieldRelease | Finalization::UserEffecting => {
                match self.teardowns.get(class).and_then(|teardown| teardown.dtor) {
                    Some(dtor) => SiteTeardown::Register(dtor),
                    None => SiteTeardown::KeepHeap,
                }
            }
        }
    }

    /// Promote `expr` and everything under it.
    fn promote(&mut self, expr: &mut HirExpr, role: SiteRole) {
        // Children first, so nested allocations are promoted too.
        walk_hir_expr_mut(self, expr);

        let class = match &expr.kind {
            HirExprKind::HeapAlloc(alloc) => alloc.ty,
            _ => return,
        };
        // A frame-escaping value may be read after the rewind, and a stdlib
        // handle is an `i64` registry handle, not a real struct.
        if self.frame_escaped.contains(&expr.id) || self.stdlib_handle_classes.contains(&class) {
            return;
        }
        let release = match self.released_at_overwrite.contains(&expr.id) {
            true => ReleasePoint::Overwrite,
            false => ReleasePoint::ScopeExit,
        };
        let finalizer = match self.teardown_for(class, role, release) {
            SiteTeardown::Nothing => None,
            SiteTeardown::Register(dtor) => Some(dtor),
            SiteTeardown::KeepHeap => return,
        };

        let old = mem::replace(&mut expr.kind, HirExprKind::Error);
        if let HirExprKind::HeapAlloc(HirAllocation {
            ty,
            args,
            unwind,
            ctor_fid,
            ctor,
            ..
        }) = old
        {
            expr.kind = HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty,
                args,
                arena: ArenaId::FRAME,
                strategy: HirAllocStrategy::ArenaBump,
                // The tier changes; the raising site does not. Rebuilding the
                // node with a fresh edge would drop whatever cleanups the
                // frame owes when this constructor throws.
                unwind,
                finalizer,
                // The promotion moves the storage, not the constructor: the
                // same site runs the same resolved one.
                ctor_fid,
                // A spliced constructor stays spliced: the arena site must not
                // invoke it again over arguments the splice already consumed.
                ctor,
            });
        }
    }
}

impl HirVisitMut for ArenaPromoter<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            if self.child_hosts.contains(&decl.local) {
                if let Some(init) = decl.init.as_mut() {
                    self.promote(init, SiteRole::HostsChildren);
                }
                return;
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        self.promote(expr, SiteRole::Plain);
    }
}
