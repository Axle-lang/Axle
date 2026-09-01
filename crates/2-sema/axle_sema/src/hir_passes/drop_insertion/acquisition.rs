//! Where the storage a binding reaches came from — the one table that answers
//! it, and the first thing the release door states.
//!
//! The kernel's ledger grants a release only against a backing whose
//! [`Origin`] somebody stated; a claim on storage nobody vouched for is
//! `Claim::Unproven` and files nothing. This module is where that statement is
//! made. Every producer that files through [`super::release`] reaches it, so
//! the question "did this body obtain this storage" has one answer for a
//! dynamic `T[]`, an owned object, a `Weak<T>` slot, an owning enum value and
//! a handle alike — and a producer that never asks it gets the refusal rather
//! than the double free.
//!
//! # What counts as acquired
//!
//! * **An allocation made here** — the allocation expressions
//!   `is_fresh_owned_alloc` names, a stack or arena `new`, a `Shared`
//!   recovery (`try_unwrap`), a `downgrade`, an enum constructor, a closure
//!   literal, an awaited result.
//! * **A call proven to hand back storage the caller solely owns** — the
//!   `returns_fresh` verdict, which now covers `T[]` returns and iterates over
//!   the call graph; or a native minting a stdlib handle, which no shim can
//!   hand back borrowed unless the metadata says so
//!   (`stdlib_opaque_returns`).
//! * **A parameter transferred in** — an `own` parameter's entry binding.
//!
//! A projection out of a container is **held**: the container releases it, and
//! a name here claims it only to say so. Everything else — a borrowed
//! parameter, a global, a call nothing proves — is no acquisition at all, and
//! the door originates nothing, so the claim comes back unproven. Which way
//! that errs: towards leaking. A value whose provenance this body cannot state
//! is left to whoever can.
//!
//! Entry: the initialiser as the author wrote it, transparent wrappers
//! included. Exit: an [`Acquisition`], or `None`.

use axle_hir::{HirExpr, HirExprKind, HirType, LocalId};
use axle_hir_facts::ownership::reclaim::is_fresh_owned_alloc;
use axle_hir_facts::place::alias::peel_transparent;
use axle_sema_kernel::ownership::Origin;

use super::Walker;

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
        let init = init?;
        let leaf = peel_transparent(init);
        if is_fresh_owned_alloc(leaf) {
            return Some(Acquisition::Allocated);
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
            | HirExprKind::Closure(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_) => Some(Acquisition::Allocated),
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
            _ => None,
        }
    }

    /// `true` when `target` is a bodiless shim handing back a stdlib handle
    /// class — a registry index the runtime minted for this call. A shim
    /// cannot hand back a borrowed handle; an Axle-bodied stdlib method that
    /// returns one of its receiver's fields is what `stdlib_opaque_returns`
    /// names, and is excluded.
    fn native_mints_handle(&self, target: &axle_hir::HirCallTarget, ty: &HirType) -> bool {
        let HirType::User(id) = ty else {
            return false;
        };
        if !self.handle_teardowns.contains_key(id) {
            return false;
        }
        self.facts.resolve(target).is_some_and(|fid| {
            self.native_fns.contains(&fid) && !self.opaque_returns.contains(&fid)
        })
    }
}
