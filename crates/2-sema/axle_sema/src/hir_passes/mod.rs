//! HIR-mutating passes — phase 2 transforms that fold constants,
//! promote stack allocations, inline trivial helpers, classify
//! parameter / local slot kinds. Each pass mutates the `HirProgram`
//! in place and runs after the lower / sema-check phase.

pub mod abs_idiom;
pub mod array_idioms;
pub mod async_lowering;
pub mod auto_vectorize;
pub(crate) mod branch_outline;
pub mod const_fold;
pub mod container_acquire;
pub mod cse;
pub mod ctor_inline;
pub mod dce;
pub mod drop_insertion;
pub mod escape;
pub mod factory_inline;
pub mod gather_prefetch;
pub mod inline_trivial;
pub mod licm;
pub(crate) mod local_nullability;
pub mod materialize_temps;
pub mod monotonic_break;
pub mod own_arg_temps;
mod param_nullability;
pub(crate) mod param_rc_convention;
pub mod peephole;
pub mod pipeline;
pub mod prim_bound_dispatch;
pub mod realloc_idiom;
pub mod refcount_balance;
pub mod return_widening;
pub mod safe_field_narrow;
pub mod self_tail_call;
pub mod slot_class;
pub mod strength_reduce;
pub(crate) mod transform;
pub mod transforms_schedule;
pub mod uninit_alloc;
pub mod upsert_idiom;

use axle_common::id_alloc::IdAllocator;
use axle_diagnostics::Span;
use axle_hir::{HirFunction, HirLocal, HirType, LocalId};

/// The next `LocalId.0` past the current maximum of `locals` (neither
/// sorted nor gap-free), `0` for an empty table.
///
/// **This alone is not a collision-free seed.** `locals` has holes: a
/// `for-of` induction is bound to a phi, so `hir_builder` mints its id
/// without pushing a `HirLocal`. When the induction holds the highest id
/// of the function, `max + 1` lands right on it. Only
/// [`HirFunction::next_local_id`] knows about the holes; this is the
/// fallback for a hand-built function whose counter was never stamped.
///
/// At the `u32` ceiling (4 billion locals in one function — unreachable
/// for real programs) there is no free id left; rather than silently
/// reuse the maximum (which would alias an existing `LocalId` and
/// corrupt a GEP / alloca), the exhausted-space invariant is asserted.
pub(crate) fn next_local_id(locals: &[HirLocal]) -> u32 {
    locals.iter().map(|l| l.id.0).max().map_or(0, |m| {
        m.checked_add(1)
            .expect("LocalId u32 space exhausted while minting a pass temporary")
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
    /// id-derived (`__ret{n}`, an async temp) spells it once, at the mint.
    pub(crate) fn fresh(
        &mut self,
        name: impl FnOnce(LocalId) -> String,
        ty: HirType,
        span: Span,
    ) -> LocalId {
        let id = self.alloc.fresh();
        self.minted.push(HirLocal {
            id,
            name: name(id),
            ty,
            span,
            ..HirLocal::default()
        });
        id
    }

    /// Append the minted locals onto `f` and raise its id counter, so the
    /// next pass to mint into `f` starts past everything this one used.
    pub(crate) fn commit_to(self, f: &mut HirFunction) {
        f.next_local_id = f.next_local_id.max(self.alloc.high_water());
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
