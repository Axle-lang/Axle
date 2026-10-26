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
//! Acquired: an allocation made here (`is_fresh_owned_alloc` — a stack or arena
//! `new`, a `Shared` recovery, a `downgrade`, an enum constructor, a closure
//! literal, an awaited result whose launch is proven to hand it over); a call
//! proven to hand back solely-owned storage (the `returns_fresh` verdict, or a
//! native minting a stdlib handle no shim can hand back borrowed —
//! `stdlib_opaque_returns`); an `own` parameter's entry binding. A projection out of a container is **held** — the container releases
//! it, a name here claims it only to say so. Everything else (a borrowed
//! parameter, a global, a call nothing proves) originates nothing, so the claim
//! comes back unproven, erring towards leaking.
//!
//! Entry: the initialiser as the author wrote it, transparent wrappers included.
//! Exit: an [`Acquisition`], or `None`.

use axle_hir::{HirExpr, HirExprKind, HirStmtKind, HirType, LocalId};

use axle_hir_facts::ownership::reclaim::{is_fresh_owned_alloc, is_fresh_owned_alloc_with};
use axle_hir_facts::place::alias::peel_transparent;
use axle_sema_kernel::ownership::Origin;

use crate::hir_passes::memory::drop_insertion::program::collectors::peel_to_backed;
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
    /// stamp [`axle_hir::HirThrowStmt::value_owned`] carries.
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
        let leaf = peel_transparent(init);
        if is_fresh_owned_alloc(leaf) {
            return Some(Acquisition::Allocated);
        }
        // `peel_transparent` reduces a block to its tail, which answers only
        // when the tail is the value: when it is a *name* the block declared —
        // an array literal binding its buffer to a temp — provenance stops one
        // link short, so follow that binding, declared here only.
        if let Some(inner) = Self::block_tail_binding_init(init) {
            return self.acquisition_of_value(inner);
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
                is_fresh_owned_alloc_with(leaf, &self.sole_use_temps)
                    .then_some(Acquisition::Allocated)
            }
            _ => None,
        }
    }

    /// The initialiser a value-position block's tail resolves to, following the
    /// block's **own** bindings.
    ///
    /// A block yields a name, and that name may be one hop from the value or
    /// several: an array literal binds the buffer, fills it, rebinds it and
    /// yields the rebinding. Each hop is a `let` the block itself declared, so
    /// each is a name whose value this block produced — following them is the
    /// same question asked one level in, not a claim on anything outside.
    ///
    /// The walk stops at the first initialiser that is not one of those hops,
    /// and that expression is the answer. A name the block did **not** declare
    /// ends it with `None`: this body's provenance for such a name is whatever
    /// its own declaration stated, and reading it here would claim storage
    /// through a tail that merely mentions it.
    ///
    /// Bounded by the statement count, so a cycle — which sema does not build,
    /// and which nothing here should hang on — terminates instead of spinning.
    fn block_tail_binding_init(init: &HirExpr) -> Option<&HirExpr> {
        let HirExprKind::Block(block) = &init.kind else {
            return None;
        };
        let decl_init = |id: &axle_hir::LocalId| {
            block.stmts.iter().find_map(|s| match &s.kind {
                HirStmtKind::VariableDecl(d) if d.local == *id => d.init.as_ref(),
                _ => None,
            })
        };
        let mut cursor = decl_init(match &peel_transparent(block.result.as_deref()?).kind {
            HirExprKind::Local(id) => id,
            _ => return None,
        })?;
        for _ in 0..block.stmts.len() {
            let leaf = peel_transparent(cursor);
            let HirExprKind::Local(id) = &leaf.kind else {
                return Some(cursor);
            };
            match decl_init(id) {
                Some(next) => cursor = next,
                None => return None,
            }
        }
        None
    }

    /// `true` when `target` is a bodiless shim handing back a stdlib handle
    /// class — a registry index the runtime minted for this call. A shim
    /// cannot hand back a borrowed handle; an Axle-bodied stdlib method that
    /// returns one of its receiver's fields is what `stdlib_opaque_returns`
    /// names, and is excluded.
    ///
    /// Asked of the **call's** type, which is where a class return carries its
    /// `own` wrapper: `srv.accept() : Socket` reaches here as `own Socket`
    /// while the local binding it is declared `Socket`, so the question is
    /// which class a single holder owns and not how the type is spelled.
    fn native_mints_handle(&self, target: &axle_hir::HirCallTarget, ty: &HirType) -> bool {
        let Some(id) = ty.sole_owned_class_id() else {
            return false;
        };
        if !self.handle_teardowns.contains_key(&id) {
            return false;
        }
        self.exit_retention
            .facts
            .resolve(target)
            .is_some_and(|fid| {
                self.native_fns.contains(&fid) && !self.opaque_returns.contains(&fid)
            })
    }
}
