//! The owned-graph plan the stack and arena twins share: which inlined containers
//! may take their owned children to the container's own tier.
//!
//! A container's synthesised destructor releases each owned child with
//! `libc::free`, so a child may leave the heap only where that destructor never
//! runs. The twins differ in what the container's tier is and in how the
//! destructor is dropped, and agree on the gate: every owned field is written
//! exactly once, at the splice, with a fresh object of exactly the declared class,
//! and that class carries no teardown of its own. The gate is atomic — one field
//! that fails it keeps every child on the heap, because a child freed by a
//! destructor that did not move with its siblings is a free of a block the
//! container's tier owns.
//!
//! The gate is one engine, [`OwnedGraphInputs::verdict`], and its answer a
//! [`ContainerVerdict`] a twin cannot drop: the clauses a tier needs but the
//! other forgot are the clauses that free a block the tier owns. Besides the
//! single-write property it refuses a stdlib handle class, a container whose
//! teardown is more than the synthesised release of its fields, a child whose own
//! teardown does anything, and a field some body overwrites after construction
//! ([`super::overwritten_fields`]) — the field-store reclaim frees the child it
//! displaces, which a block of the container's tier cannot take.
//!
//! The plan is read off the whole body before any rewrite, so a store that breaks
//! the single-write property is seen while the nodes are still where the scan
//! found them.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{CtorDisposition, Finalization};

use axle_hir::expr::{HirAllocation, HirExpr, HirExprKind};
use axle_hir::program::{HirTypeDef, OwnedChild};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::overwritten_fields::OverwrittenFields;
use super::owned_util::ClassTeardowns;

/// The tier a container sits on when the plan is read — the allocation kind that
/// marks an inlined container site in the body at that moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContainerTier {
    /// After the stack pass: a container it kept is a `StackAlloc`.
    Stack,
    /// Before the arena pass: a candidate for the arena is still a `HeapAlloc`.
    Arena,
}

impl ContainerTier {
    /// The allocation `init` makes when it is an inlined container site of this
    /// tier. Only a site `ctor_inline` spliced qualifies: its own record says the
    /// constructor body is open in the caller, so the field stores that follow are
    /// the container's initialisation.
    fn container_site(self, init: &HirExpr) -> Option<&HirAllocation> {
        let alloc = match self {
            ContainerTier::Stack => match &init.kind {
                HirExprKind::StackAlloc(alloc) => Some(alloc),
                _ => None,
            },
            ContainerTier::Arena => match &init.kind {
                HirExprKind::HeapAlloc(alloc) => Some(alloc),
                _ => None,
            },
        };
        alloc.filter(|alloc| alloc.ctor == CtorDisposition::InlinedAtSite)
    }
}

/// A `let` bound to an inlined container.
#[derive(Clone, Copy, Debug)]
pub(super) struct Container {
    /// The binding.
    pub local: LocalId,
    /// The class the site constructs.
    pub class: TypeId,
}

/// A container that passed the gate, with the fields whose children move with it.
#[derive(Debug)]
pub(super) struct PlannedContainer {
    pub container: Container,
    pub children: Vec<OwnedChild>,
}

/// What the stores into one `(container, field)` slot say.
#[derive(Default)]
struct FieldStores {
    /// Writers of the slot, whatever their spelling.
    count: usize,
    /// The class of the object a single plain assignment allocates there; `None`
    /// when the last writer stores anything else. Meaningful only at `count == 1`.
    fresh_class: Option<TypeId>,
}

/// One body walk collecting the inlined containers of a tier and the stores into
/// their fields.
pub(super) struct OwnedGraphScan {
    tier: ContainerTier,
    containers: Vec<Container>,
    stores: HashMap<(LocalId, FieldIndex), FieldStores>,
}

impl OwnedGraphScan {
    /// Scan `block` for the containers of `tier`.
    pub(super) fn of_block(block: &HirBlock, tier: ContainerTier) -> Self {
        let mut scan = OwnedGraphScan {
            tier,
            containers: Vec::new(),
            stores: HashMap::new(),
        };
        scan.visit_block(block);
        scan
    }

    /// The containers that pass `inputs`' gate, each with the fields whose
    /// children move with it.
    pub(super) fn plan(&self, inputs: &OwnedGraphInputs<'_>) -> Vec<PlannedContainer> {
        self.containers
            .iter()
            .filter_map(|container| {
                let children = inputs.verdict(self, container).ok()?;
                Some(PlannedContainer {
                    container: *container,
                    children,
                })
            })
            .collect()
    }

    /// Every container's verdict, in body order.
    #[cfg(test)]
    pub(super) fn verdicts(&self, inputs: &OwnedGraphInputs<'_>) -> Vec<ContainerVerdict> {
        self.containers
            .iter()
            .map(|container| inputs.verdict(self, container))
            .collect()
    }

    /// Whether `child`'s slot in `local` is written once, by a fresh object of the
    /// declared class.
    fn is_single_fresh_object(&self, local: LocalId, child: &OwnedChild) -> bool {
        self.stores
            .get(&(local, child.index))
            .is_some_and(|slot| slot.count == 1 && slot.fresh_class == Some(child.class))
    }
}

/// What the gate reads about the program beyond the body, every table built once
/// by the caller.
pub(super) struct OwnedGraphInputs<'a> {
    /// The class table, indexed by [`TypeId`].
    pub types: &'a [(TypeId, HirTypeDef)],
    /// What tearing each class down does.
    pub teardowns: &'a ClassTeardowns,
    /// The classes the runtime mints as registry handles: none is a real struct,
    /// container or child.
    pub stdlib_handle_classes: &'a HashSet<TypeId>,
    /// The fields some body overwrites after construction.
    pub overwritten: &'a OverwrittenFields,
}

/// Why a container keeps its children on the heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The class owns no child, or holds a field a bulk reclaim would leak.
    NotAPlainOwner,
    /// The container's teardown is not the synthesised release of its own fields,
    /// so the destructor a promotion drops is not the whole of it.
    TeardownIsNotFieldRelease,
    /// The container or a child is a stdlib handle class.
    StdlibHandle,
    /// The field is not written exactly once, at the splice, by a fresh object of
    /// exactly the declared class.
    FieldNotSingleFreshObject,
    /// The child's class tears down by something other than nothing.
    ChildNeedsTeardown,
    /// A body somewhere replaces the field after construction, and the
    /// replacement frees what it displaces.
    FieldOverwritten,
}

/// The gate's answer for one container: the children that move with it, or the
/// reason none does. The gate is atomic, so there is no partial verdict, and a
/// caller cannot drop the answer unread.
pub(super) type ContainerVerdict = Result<Vec<OwnedChild>, Refusal>;

impl OwnedGraphInputs<'_> {
    /// Judge `container` against the whole gate both twins share, so a tier that
    /// forgets a clause is a tier the gate itself still holds.
    pub(super) fn verdict(&self, scan: &OwnedGraphScan, container: &Container) -> ContainerVerdict {
        let class = container.class;
        let Some(children) = self
            .types
            .get(class.index())
            .and_then(|(_, definition)| definition.owned_children_of_plain_owner())
            .filter(|children| !children.is_empty())
        else {
            return Err(Refusal::NotAPlainOwner);
        };
        if self.stdlib_handle_classes.contains(&class) {
            return Err(Refusal::StdlibHandle);
        }
        if self.teardowns.field_release_destructor(class).is_none() {
            return Err(Refusal::TeardownIsNotFieldRelease);
        }
        let refusal = children
            .iter()
            .find_map(|child| self.refusal_of_child(scan, container, child));
        match refusal {
            Some(refusal) => Err(refusal),
            None => Ok(children),
        }
    }

    /// The reason `child` cannot leave the heap with its container, if there is one.
    fn refusal_of_child(
        &self,
        scan: &OwnedGraphScan,
        container: &Container,
        child: &OwnedChild,
    ) -> Option<Refusal> {
        if !scan.is_single_fresh_object(container.local, child) {
            return Some(Refusal::FieldNotSingleFreshObject);
        }
        if self.stdlib_handle_classes.contains(&child.class) {
            return Some(Refusal::StdlibHandle);
        }
        if self.teardowns.finalization_of(child.class) != Finalization::Trivial {
            return Some(Refusal::ChildNeedsTeardown);
        }
        self.overwritten
            .holds(container.class, child.index)
            .then_some(Refusal::FieldOverwritten)
    }
}

impl HirVisit for OwnedGraphScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let site = decl
                .init
                .as_ref()
                .and_then(|init| self.tier.container_site(init));
            if let Some(alloc) = site {
                self.containers.push(Container {
                    local: decl.local,
                    class: alloc.ty,
                });
            }
        }
        walk_hir_stmt(self, stmt);
    }

    /// Every writer counts — a plain and a compound assignment, an increment, an
    /// address taken — so a field written once plainly and again by any of them
    /// does not pass the single-write gate with a superseded value still bound.
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(write) = expr.field_write() {
            if let HirExprKind::Local(local) = &write.receiver.kind {
                let slot = self.stores.entry((*local, write.index)).or_default();
                slot.count += 1;
                slot.fresh_class = write.stored.and_then(|stored| match &stored.kind {
                    HirExprKind::HeapAlloc(alloc) => Some(alloc.ty),
                    _ => None,
                });
            }
        }
        walk_hir_expr(self, expr);
    }
}
