//! `HirBoundsPrecheck` — the once-per-loop check that stands in for the
//! per-iteration guards of a group of array accesses.
//!
//! Stamped by `axle_sema_passes::hir_analyses::loop_bounds_hoist` (and restated by
//! `hir_passes::auto_vectorize` for a vector main loop) on the outermost loop of
//! the nest it covers; codegen evaluates it in that loop's preheader and every
//! access the group speaks for runs with its guard `Elided`.
//!
//! A group is the set of indices `base + o + Σ stride_l · j_l`, one per offset
//! `o` in [`HirBoundsPrecheck::window`], where `j_l ∈ [0, T_l)` counts the
//! iterations of level `l` and `T_l` is read off the level's first value, limit
//! and step. The precheck traps unless, over the whole nest,
//!
//! ```text
//!   min ≥ 0,   max + extent ≤ length,   and   max + 1 ≤ index_limit
//! ```
//!
//! behind a non-vacuity test: when any level runs no iteration, no access of
//! the group runs either, and the precheck evaluates nothing. The arithmetic
//! argument — why passing makes every guard redundant and failing means the
//! loop would have trapped — is `axle_sema_kernel::induction::span`.

use std::iter;

use serde::{Deserialize, Serialize};

use axle_common::span_width::SpanWidth;
use axle_common::IntKind;

use crate::expr::HirExpr;
use crate::HirLenSource;

/// One array access group's hoisted bounds obligation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirBoundsPrecheck {
    /// The array place — a `Local`, `Param` or field chain of one.
    pub receiver: HirExpr,
    /// Where the precheck reads `receiver`'s element count from — copied from
    /// the accesses it subsumes, so the hoisted check and the guards it
    /// replaces can never disagree about which length they mean.
    #[serde(default)]
    pub len_source: HirLenSource,
    /// The loops of the nest the group's accesses sit in, outermost first.
    pub levels: Vec<HirPrecheckLevel>,
    /// The reference index on the first iteration of every level, as the
    /// preheader evaluates it: the machine value the accesses start from,
    /// extended by its own type's signedness. An index computed in wrapping
    /// arithmetic is always signed (sema refuses an unsigned one), so its
    /// value lies in `[−L, L)` as the kernel's argument needs.
    pub base: HirExpr,
    /// The offsets past `base` the group reaches on one iteration.
    pub window: HirPrecheckWindow,
    /// Elements one access spans from its index: 1 for an element access.
    #[serde(default = "unit_extent")]
    pub extent: u32,
    /// `2^(bits − 1)` when the index is computed in a width narrower than 64
    /// bits: the ceiling must also stay under it, or the elided access,
    /// wrapping at its own width, forms a value other than the one checked.
    #[serde(default)]
    pub index_limit: Option<i64>,
    /// The width the span is formed in, chosen by sema from the widths of the
    /// values it reads (`axle_sema_kernel::induction::span_width`). The
    /// default, 128 bits, holds every span the kernel admits.
    #[serde(default)]
    pub width: SpanWidth,
}

/// One loop of a precheck's nest: `j` counts iterations of
/// `first, first + step, …` while below `limit`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirPrecheckLevel {
    /// The induction's first value, as the preheader reads it.
    pub first: HirExpr,
    /// The exclusive bound the loop header tests the induction against.
    pub limit: HirExpr,
    /// The induction's literal increment, `≥ 1`.
    pub step: u32,
    /// How far one iteration of this level moves the group's index; negative
    /// when it runs down, 0 when the index does not depend on this level.
    pub stride: i64,
}

/// The literal offsets `[lo, hi]` past the reference index one iteration of
/// the group reaches, `0 ≤ lo ≤ hi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HirPrecheckWindow {
    /// The smallest offset an iteration reaches.
    pub lo: i64,
    /// The largest offset an iteration reaches.
    pub hi: i64,
}

impl HirBoundsPrecheck {
    /// The widest integer among the values the precheck reads — the base and
    /// every level's first value and limit. A non-integer operand answers 64,
    /// the width no narrowing argument covers.
    pub fn operand_bits(&self) -> u32 {
        iter::once(&self.base)
            .chain(self.levels.iter().flat_map(|l| [&l.first, &l.limit]))
            .map(|e| e.ty.int_kind().map_or(64, IntKind::bits))
            .max()
            .unwrap_or(64)
    }

    /// Every expression the precheck evaluates, for the walkers.
    pub fn exprs(&self) -> impl Iterator<Item = &HirExpr> {
        [&self.receiver, &self.base].into_iter().chain(
            self.levels
                .iter()
                .flat_map(|level| [&level.first, &level.limit]),
        )
    }

    /// [`Self::exprs`], mutably.
    pub fn exprs_mut(&mut self) -> impl Iterator<Item = &mut HirExpr> {
        [&mut self.receiver, &mut self.base].into_iter().chain(
            self.levels
                .iter_mut()
                .flat_map(|level| [&mut level.first, &mut level.limit]),
        )
    }
}

/// Serde default for [`HirBoundsPrecheck::extent`].
fn unit_extent() -> u32 {
    1
}
