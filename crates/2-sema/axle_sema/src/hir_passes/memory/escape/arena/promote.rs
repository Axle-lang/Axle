//! HIR rewriter — converts a `HirExprKind::HeapAlloc` whose id is
//! **not** in the frame-escape map to a `HirExprKind::ArenaAlloc`.
//!
//! Every heap allocation it meets files its verdict in the decision journal:
//! taken, with what the arena registers for it, or refused, with the escape
//! route or the teardown that kept it on the heap.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    ArenaId, Finalization, FunctionId, HirAllocStrategy, HirAllocation, HirArenaAllocation,
    HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, LocalId, Reason, TypeId,
};

use super::super::owned_util::ClassTeardowns;
use super::frame_escape::EscapeRoute;

/// File the arena's verdict for the allocation at `node`.
fn note(node: HirNodeId, outcome: Outcome, detail: String) {
    record(move || Decision {
        pass: "escape_promote",
        function: None,
        node: Some(node),
        subject: Subject::AllocationTier,
        outcome,
        detail,
    });
}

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

pub(super) struct ArenaPromoter<'h> {
    /// The allocations that escape the function, with the route each took.
    pub(super) frame_escaped: HashMap<HirNodeId, EscapeRoute>,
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
    /// A user `drop()` runs at the rewind of the scope that owns the site,
    /// newest first, whether or not a store superseded the object before: the
    /// arena is late by contract, and a superseded value shares the tier of
    /// the slot's other values so that one rewind drains them all.
    fn teardown_for(&self, class: TypeId, role: SiteRole) -> SiteTeardown {
        match self.teardowns.finalization_of(class) {
            Finalization::Trivial => SiteTeardown::Nothing,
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
        if let Some(route) = self.frame_escaped.get(&expr.id) {
            let detail = format!("the arena refuses it: {}", route.detail());
            return note(expr.id, Outcome::Declined(Blocker::EscapesFrame), detail);
        }
        if self.stdlib_handle_classes.contains(&class) {
            let detail = "the arena refuses it: a handle class has no storage".to_string();
            return note(
                expr.id,
                Outcome::Declined(Blocker::HandleClassHasNoStorage),
                detail,
            );
        }
        let finalizer = match self.teardown_for(class, role) {
            SiteTeardown::Nothing => None,
            SiteTeardown::Register(dtor) => Some(dtor),
            SiteTeardown::KeepHeap => {
                let detail = "the arena refuses it: its teardown has no destructor to register";
                return note(
                    expr.id,
                    Outcome::Declined(Blocker::TeardownHasNoDestructor),
                    detail.to_string(),
                );
            }
        };
        let detail = match finalizer {
            Some(_) => "the arena takes it, with its destructor registered for the rewind",
            None => "the arena takes it: the rewind reclaims everything it owns",
        };
        note(
            expr.id,
            Outcome::Applied(Reason::ScopeEscapeOnly),
            detail.to_string(),
        );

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
