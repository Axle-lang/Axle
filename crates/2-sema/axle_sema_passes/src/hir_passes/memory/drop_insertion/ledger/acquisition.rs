//! Where the storage a binding reaches came from — the one table that answers it,
//! and the first thing the release door states.
//!
//! The kernel's ledger grants a release only against a backing whose [`Origin`]
//! somebody stated; a claim on storage nobody vouched for is `Claim::Unproven` and
//! files nothing. This is where that statement is made, reached by every producer
//! that files through `ledger::release`, so "did this body obtain this storage"
//! has one answer for a dynamic `T[]`, an owned object, a `Weak<T>` slot, an
//! owning enum value and a handle alike.
//!
//! Acquired: an allocation made here ([`is_fresh_owned_alloc`] — a stack or
//! arena `new`, a `Shared` recovery, a `downgrade`, an enum constructor, a
//! closure literal, an awaited result whose launch is proven to hand it over);
//! a call proven to hand back solely-owned storage (the `returns_fresh`
//! verdict, or a native minting a stdlib handle no shim can hand back
//! borrowed and did not hand back an argument — `stdlib_opaque_returns`,
//! `stdlib_returned_arguments`); an `own` parameter's entry binding.
//!
//! A projection out of a container is **held** — the container releases it,
//! a name here claims it only to say so.
//!
//! Everything else (a borrowed parameter, a global, a call nothing proves)
//! originates nothing, so the claim comes back unproven, erring towards
//! leaking.
//!
//! Entry: the initialiser as the author wrote it, transparent wrappers included.
//! Exit: an [`Acquisition`], or `None`.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};

use axle_sema_facts::ownership::literal_block::block_tail_binding_init;
use axle_sema_facts::ownership::reclaim::{is_fresh_owned_alloc, is_fresh_owned_alloc_with};
use axle_sema_ownership::ledger::Origin;

use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::LiteralSources;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::program::collectors::peel_to_backed;
use crate::hir_passes::memory::drop_insertion::walk::branch_owner::BranchOwnership;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// How this body came to hold the storage a binding reaches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Acquisition {
    /// An allocation expression evaluated here.
    Allocated,
    /// A call whose callee provably hands back storage the caller solely
    /// owns.
    FreshCall,
    /// An `own` parameter, transferred by the caller.
    Transferred,
    /// A field or element of a container, which the container releases.
    Container,
}

impl Acquisition {
    /// The origin the ledger files this acquisition under.
    pub(super) fn origin(self) -> Origin {
        match self {
            Acquisition::Allocated | Acquisition::FreshCall | Acquisition::Transferred => {
                Origin::Acquired
            }
            Acquisition::Container => Origin::Held,
        }
    }
}

impl Walker<'_> {
    /// What this body knows when it asks whether a struct literal takes a
    /// value over.
    pub(in super::super) fn literal_sources(&self) -> LiteralSources<'_> {
        LiteralSources {
            temps: &self.sole_use_temps,
            callees: CalleeReturns {
                facts: self.tables.exit_retention.facts,
                proven: self.tables.returns_owned_fresh,
                dispatch: self.tables.trait_dispatch,
            },
        }
    }

    /// How this body obtained what `local` is initialised with, or `None` when
    /// it did not — a borrowed parameter, a global, a call nothing proves.
    pub(super) fn acquisition_of(
        &self,
        local: LocalId,
        init: Option<&HirExpr>,
    ) -> Option<Acquisition> {
        if self.adopted_params.contains(&local) {
            return Some(Acquisition::Transferred);
        }
        self.acquisition_of_value(init?)
    }

    /// `true` when this frame is the sole owner of what `value` names — the
    /// stamp [`axle_hir::stmt::HirThrowStmt::value_owned`] carries.
    ///
    /// A name answers through the ledger, and needs **both** halves: the frame
    /// must hold the release, and must have [`Origin::Acquired`] it. Holding
    /// alone is not ownership — `let b = h.exc;` is filed against the field's
    /// backing so the reclaim can reach it, and the container's destructor
    /// releases the same object, so a throw that gave it away would free it
    /// twice. A borrowed parameter and a `catch` binding hold no release at
    /// all.
    ///
    /// A value with no name answers through its own provenance: an allocation
    /// made here, or a call proven to hand storage over.
    pub(in super::super) fn thrown_value_is_owned_here(&self, value: &HirExpr) -> bool {
        match peel_to_backed(value, self.self_param) {
            Some(name) => {
                self.releases.holds_release(&name)
                    && self.releases.origin(&name) == Some(Origin::Acquired)
            }
            None => matches!(
                self.acquisition_of_value(value),
                Some(Acquisition::Allocated | Acquisition::FreshCall)
            ),
        }
    }

    /// [`Self::acquisition_of`] asked of a value with no name to it.
    fn acquisition_of_value(&self, init: &HirExpr) -> Option<Acquisition> {
        let leaf = init.peel_transparent();
        if is_fresh_owned_alloc(leaf) {
            return Some(Acquisition::Allocated);
        }

        // `peel_transparent` reduces a block to its tail, which answers only
        // when the tail is the value: when it is a *name* the block declared —
        // an array literal binding its buffer to a temp — provenance stops one
        // link short, so follow that binding, declared here only.
        if let Some(inner) = block_tail_binding_init(init) {
            return self.acquisition_of_value(inner);
        }
        // A branch is this body's when every arm is. `branch_ownership` already
        // sends a mix of stack and heap arms to `Unowned`, so either storage
        // that survives it is one a single release serves.
        if leaf.is_branching_value() {
            return match self.branch_ownership(leaf) {
                BranchOwnership::Heap { .. } | BranchOwnership::Stack(_) => {
                    Some(Acquisition::Allocated)
                }
                BranchOwnership::Unowned => None,
            };
        }
        match &leaf.kind {
            // A stack or arena `new` is an allocation this frame made; the
            // shared one is off the ledger, but its provenance is no less
            // this body's.
            HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::Closure(_) => Some(Acquisition::Allocated),

            // A settled task's value is this body's only when its launch is
            // proven to hand it over; an alias stays its real owner's.
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => self
                .awaited
                .awaited_owned(leaf)
                .then_some(Acquisition::Allocated),
            HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_) => {
                Some(Acquisition::Container)
            }
            HirExprKind::Call(call) => {
                if self.call_returns_fresh_owned(Some(init))
                    || self.call_returns_owned_closure(Some(init))
                    || self.native_mints_handle(&call.target, &init.ty)
                {
                    Some(Acquisition::FreshCall)
                } else {
                    None
                }
            }

            // A struct literal written here: `is_fresh_owned_alloc` decides —
            // a literal whose owning fields were all allocated at it is storage
            // this body obtained, one handed a buffer from elsewhere is not.
            // The same question a return path and a store ask.
            HirExprKind::StructInit(_) => {
                // Asked **with** this function's temps: lowering parks a
                // producer in one before a literal takes it over, so the field
                // reads a local and the expression alone cannot say the buffer
                // was fresh.
                is_fresh_owned_alloc_with(leaf, &self.literal_sources())
                    .then_some(Acquisition::Allocated)
            }
            _ => None,
        }
    }

    /// `true` when `target` is a bodiless shim handing back a stdlib handle
    /// class — a registry index the runtime minted for this call. A stdlib
    /// function whose result it did not mint is excluded: one returning a
    /// field of its receiver (`stdlib_opaque_returns`), and one returning an
    /// argument whole, a fluent setter's receiver (`stdlib_returned_arguments`),
    /// the fact the result-alias reading of the same call states. Counting
    /// either as minted would give a handle already owned a second releaser.
    ///
    /// Asked of the **call's** type, which is where a class return carries its
    /// `own` wrapper: `srv.accept() : Socket` reaches here as `own Socket`
    /// while the local binding it is declared `Socket`, so the question is
    /// which class a single holder owns and not how the type is spelled.
    fn native_mints_handle(&self, target: &HirCallTarget, ty: &HirType) -> bool {
        let Some(id) = ty.sole_owned_class_id() else {
            return false;
        };
        if !self.tables.handle_teardowns.contains_key(&id) {
            return false;
        }
        self.tables
            .exit_retention
            .facts
            .resolve(target)
            .is_some_and(|fid| {
                self.tables.native_fns.contains(&fid)
                    && !self.tables.unminted_returns.contains(&fid)
            })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{
        CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr,
    };

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::{local_operand, Fixture};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `local.field`, a read out of a container: the container releases what it
    /// reads, so the read is not this body's to free.
    fn field_read_of(local: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local_operand(local)),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    /// A call to function 0 that no table proves hands storage over.
    fn unproven_call() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// A field read is a container's storage, which the container releases, so
    /// it files as held and never as acquired by this body.
    #[test]
    fn test_acquisition_of_a_field_read_is_a_container_read() {
        let mut fx = Fixture::new();
        let w = fx.walker();
        assert_eq!(
            w.acquisition_of(LocalId::new(0), Some(&field_read_of(1))),
            Some(Acquisition::Container)
        );
    }

    /// `let b = a` names storage another local reaches; it originates nothing
    /// by itself, so the claim on `b` must come from the backing `a` holds.
    #[test]
    fn test_acquisition_of_a_bare_local_read_is_none() {
        let mut fx = Fixture::new();
        let w = fx.walker();
        assert_eq!(
            w.acquisition_of(LocalId::new(0), Some(&local_operand(1))),
            None
        );
    }

    /// A call nothing proves hands back storage of unknown owner, so the binding
    /// it initialises acquires nothing and its release is left alone.
    #[test]
    fn test_acquisition_of_an_unproven_call_is_none() {
        let mut fx = Fixture::new();
        let w = fx.walker();
        assert_eq!(
            w.acquisition_of(LocalId::new(0), Some(&unproven_call())),
            None
        );
    }

    /// A container read files as held: the release door reads that origin to
    /// decide the read is not a release this body owes.
    #[test]
    fn test_acquisition_origin_of_a_container_read_is_held() {
        assert!(matches!(Acquisition::Container.origin(), Origin::Held));
    }

    /// An `own` parameter's entry binding is storage the caller transferred, so
    /// its origin is acquired and this body releases it.
    #[test]
    fn test_acquisition_origin_of_a_transferred_parameter_is_acquired() {
        assert!(matches!(
            Acquisition::Transferred.origin(),
            Origin::Acquired
        ));
    }

    /// A call the proof says hands storage over is acquired by the caller.
    #[test]
    fn test_acquisition_origin_of_a_fresh_call_is_acquired() {
        assert!(matches!(Acquisition::FreshCall.origin(), Origin::Acquired));
    }

    /// An allocation evaluated here is this body's storage, acquired.
    #[test]
    fn test_acquisition_origin_of_an_allocation_is_acquired() {
        assert!(matches!(Acquisition::Allocated.origin(), Origin::Acquired));
    }
}
