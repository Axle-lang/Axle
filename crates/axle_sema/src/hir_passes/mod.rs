//! HIR-mutating passes — phase 2 transforms that fold constants,
//! promote stack allocations, inline trivial helpers, classify
//! parameter / local slot kinds. Each pass mutates the `HirProgram`
//! in place and runs after the lower / sema-check phase.

pub mod abs_idiom;
pub mod array_idioms;
pub mod async_lowering;
pub mod auto_vectorize;
pub mod const_fold;
pub mod cse;
pub mod dce;
pub mod drop_insertion;
pub mod escape;
pub mod inline_trivial;
pub mod licm;
pub mod materialize_temps;
pub mod monotonic_break;
pub mod peephole;
pub mod pipeline;
pub mod prim_bound_dispatch;
pub mod refcount_balance;
pub mod return_widening;
pub mod self_tail_call;
pub mod slot_class;
pub mod strength_reduce;
pub mod transforms_schedule;
pub mod uninit_alloc;

use axle_common::id_alloc::IdAllocator;
use axle_diagnostics::Span;
use axle_hir::{HirLocal, HirType, LocalId};

/// Mint a fresh `LocalId` past the current max and push a default
/// `HirLocal` carrying it, returning the id. The one home for the
/// "next id + push a pass temporary" dance; a pass that mints one local
/// at a time off the live `locals` vec calls this instead of re-spelling
/// the `next_local_id` + `HirLocal { .. ..default() }` literal.
///
/// This recomputes the max per call (via [`next_local_id`]) — fine for a
/// pass minting a handful of temporaries; a pass minting many in a tight
/// loop keeps its own O(1) running counter instead.
pub(crate) fn push_local(
    locals: &mut Vec<HirLocal>,
    name: &str,
    ty: HirType,
    span: Span,
) -> LocalId {
    let id = LocalId::new(next_local_id(locals));
    locals.push(HirLocal {
        id,
        name: name.to_string(),
        ty,
        span,
        ..HirLocal::default()
    });
    id
}

/// The next collision-free `LocalId.0` for a pass that mints a temporary:
/// one past the current maximum (`locals` is neither sorted nor gap-free),
/// `0` for an empty table. Shared by the temp-minting passes (`cse`,
/// `self_tail_call`, `drop_insertion`).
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

/// A pass-temporary local minter: a monotone [`IdAllocator<LocalId>`] (the
/// checked bump — no open-coded `+= 1` / `saturating_add` alias hazard)
/// plus a detached buffer of the `HirLocal`s it mints. The caller appends
/// the buffer onto the function's live `locals` with [`Self::append_to`]
/// after the walk, so the minter needs no borrow of `f.locals` during
/// mutation.
///
/// Seed with [`Self::seeded`] (one past the current max — a fresh id never
/// aliases an existing local; seeding at `len()` would).
pub(crate) struct LocalMinter {
    alloc: IdAllocator<LocalId>,
    minted: Vec<HirLocal>,
}

impl LocalMinter {
    /// Seed the id counter one past the current max local of `locals`.
    pub(crate) fn seeded(locals: &[HirLocal]) -> Self {
        Self {
            alloc: IdAllocator::new(next_local_id(locals)),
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

    /// Append the minted locals onto a function's live `locals` vector.
    pub(crate) fn append_to(self, locals: &mut Vec<HirLocal>) {
        let mut minted = self.minted;
        locals.append(&mut minted);
    }
}
