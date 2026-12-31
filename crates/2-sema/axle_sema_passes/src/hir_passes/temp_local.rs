//! Pass-temporary `LocalId` minting: the seed a transform must start from,
//! and the monotone minter that hands ids out during its walk.
//!
//! A pass that introduces a local cannot take `locals.len()` as its counter —
//! `locals` has holes, so the length aliases an id already handed out — and
//! cannot take the table maximum alone, because a `for-of` induction carries
//! an id with no `HirLocal` behind it. [`mint_seed`] is the one place that
//! knows both, and [`LocalMinter`] is the only thing that bumps past it.

use axle_common::id_alloc::IdAllocator;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{LaunchJoins, LocalRole};

use axle_hir::program::{HirFunction, HirLocal};

/// The next `LocalId` past the current maximum of `locals` (neither
/// sorted nor gap-free), `0` for an empty table.
///
/// **This alone is not a collision-free seed.** `locals` has holes: a
/// `for-of` induction is bound to a phi, so `hir_builder` mints its id
/// without pushing a `HirLocal`. When the induction holds the highest id
/// of the function, `max + 1` lands right on it. Only
/// [`HirFunction::next_local_id`] knows about the holes; this is the
/// fallback for a hand-built function whose counter was never stamped.
///
/// A maximum of `u32::MAX` would need a table of 2^32 `HirLocal`s in memory, so
/// the increment cannot overflow; silently reusing the maximum instead would
/// alias an existing `LocalId` and corrupt a GEP / alloca.
pub(crate) fn next_local_id(locals: &[HirLocal]) -> u32 {
    locals.iter().map(|l| u32::from(l.id)).max().map_or(0, |m| {
        m.checked_add(1).expect(
            "a function holds fewer than 2^32 locals, so its largest LocalId has a successor",
        )
    })
}

/// The seed a minter must start from for `f`: past every id the function
/// ever handed out, and past every local it still lists. The two agree in
/// a lowered function; the `max` keeps a hand-built or already-rewritten
/// one safe.
pub(crate) fn mint_seed(f: &HirFunction) -> u32 {
    f.next_local_id.max(next_local_id(&f.locals))
}

/// A pass-temporary local minter: a monotone [`IdAllocator<LocalId>`] (the
/// checked bump — no open-coded `+= 1` / `saturating_add` alias hazard)
/// plus a detached buffer of the `HirLocal`s it mints. The caller appends
/// the buffer onto the function's live `locals` with [`Self::commit_to`]
/// after the walk, so the minter needs no borrow of `f.locals` during
/// mutation.
///
/// Seed with [`Self::for_function`] — never with `locals.len()` (aliases a
/// gap) nor with `max(locals) + 1` alone (aliases a `for-of` induction,
/// which carries an id but no `HirLocal`).
pub(crate) struct LocalMinter {
    alloc: IdAllocator<LocalId>,
    minted: Vec<HirLocal>,
}

impl LocalMinter {
    /// Seed the id counter past every id `f` has ever handed out.
    pub(crate) fn for_function(f: &HirFunction) -> Self {
        Self {
            alloc: IdAllocator::new(mint_seed(f)),
            minted: Vec::new(),
        }
    }

    /// Seed from an already-computed [`mint_seed`], for a caller that
    /// cannot hold the `&HirFunction` across the walk.
    pub(crate) fn from_seed(seed: u32) -> Self {
        Self {
            alloc: IdAllocator::new(seed),
            minted: Vec::new(),
        }
    }

    /// Mint a fresh `LocalId` and record a default `HirLocal` for it. `name`
    /// receives the freshly-minted id so a caller whose naming convention is
    /// id-derived (`__ret{n}`, a machine temp) spells it once, at the mint.
    pub(crate) fn fresh(
        &mut self,
        name: impl FnOnce(LocalId) -> String,
        ty: HirType,
        span: Span,
    ) -> LocalId {
        self.fresh_in_role(name, ty, span, LocalRole::default())
    }

    /// [`Self::fresh`] for a local the compiler mints for a purpose a proof
    /// must tell apart from an author's binding.
    pub(crate) fn fresh_in_role(
        &mut self,
        name: impl FnOnce(LocalId) -> String,
        ty: HirType,
        span: Span,
        role: LocalRole,
    ) -> LocalId {
        let id = self.alloc.fresh();
        let mut local = HirLocal {
            id,
            name: name(id),
            ty,
            span,
            ..HirLocal::default()
        };
        local.set_role(role);
        self.minted.push(local);
        id
    }

    /// Mint the name a pattern binds in place of `binder`, whose value is copied
    /// from it. The payload is taken out of the enum where the pattern binds, so
    /// that stamp goes to the new name; `binder` keeps the releases it owes.
    pub(crate) fn fresh_binder_for(&mut self, binder: &HirLocal) -> LocalId {
        let id = self.fresh(|_| binder.name.clone(), binder.ty.clone(), binder.span);
        if let Some(minted) = self.minted.last_mut() {
            minted.set_binder_owns_payload(binder.binder_owns_payload);
        }
        id
    }

    /// Re-stamp the role of a local this minter minted, when a later fact of
    /// the walk changes what the local is for. A local it did not mint is left
    /// as it is.
    pub(crate) fn restamp_role(&mut self, local: LocalId, role: LocalRole) {
        if let Some(minted) = self.minted.iter_mut().find(|minted| minted.id == local) {
            minted.set_role(role);
        }
    }

    /// Stamp a local this minter minted as lent to a task the frame awaits ahead of every
    /// normal exit. A local it did not mint is left as it is.
    pub(crate) fn lend_to_an_awaited_task(&mut self, local: LocalId) {
        if let Some(minted) = self.minted.iter_mut().find(|minted| minted.id == local) {
            minted.set_launch_joins(LaunchJoins::AwaitedAtEveryNormalExit);
        }
    }

    /// Whether `local` is a name this minter handed out.
    pub(crate) fn has_minted(&self, local: LocalId) -> bool {
        self.minted.iter().any(|minted| minted.id == local)
    }

    /// Append the minted locals onto `f` and raise its id counter, so the
    /// next pass to mint into `f` starts past everything this one used.
    pub(crate) fn commit_to(self, f: &mut HirFunction) {
        f.raise_next_local_id(self.alloc.high_water());
        let mut minted = self.minted;
        f.locals.append(&mut minted);
    }

    /// Append the minted locals onto a bare `locals` vector, leaving no
    /// counter to raise. Test-only: a pass minting into a real
    /// `HirFunction` uses [`Self::commit_to`], which also raises the id
    /// counter so the next pass cannot reuse what this one took.
    #[cfg(test)]
    pub(crate) fn append_to(self, locals: &mut Vec<HirLocal>) {
        let mut minted = self.minted;
        locals.append(&mut minted);
    }
}
