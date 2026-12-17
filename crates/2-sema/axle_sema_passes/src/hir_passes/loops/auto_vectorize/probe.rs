//! Whether a function holds a loop the vectoriser accepts, asked without
//! rewriting anything.
//!
//! `simd_multiversion` asks it before deciding to copy a function whose body
//! holds no vector yet: a loop the rewrite will widen is work an `x86-64-v3`
//! copy runs in one register. The answer is the rewrite itself
//! ([`Vectorizer::try_vectorize_at`]: entry door, engine verdict and exit door),
//! run on scratch copies of what it mints into and thrown away, so a loop is
//! accepted exactly when the rewrite would produce it.
//!
//! Entry: one function, read only. Exit: the accepted loops' anchors; the
//! function, the node-id allocator and the program are untouched.

use axle_common::SimdCapabilities;
use axle_hir_core::ids::HirNodeId;

use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::place::counts::BufferCounts;
use axle_sema_kernel::pass::Changed;

use crate::hir_passes;
use crate::hir_passes::idioms::array_idioms::alias::AliasMap;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// A loop the vectoriser rewrites, and the lanes its rewrite computes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes) struct AcceptedLoop {
    /// The node that names the loop in its function (`HirLoop::anchor`).
    pub(in crate::hir_passes) anchor: HirNodeId,
    pub(in crate::hir_passes) lanes: LaneKind,
}

/// What the vector values of a rewritten loop hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes) enum LaneKind {
    /// At least one vector of `f32` or `f64` lanes.
    Float,
    /// Integer lanes only.
    Integer,
}

/// The outermost loops of `f` the vectoriser rewrites when planned for `caps`,
/// in body order.
pub(in crate::hir_passes) fn accepted_loops(
    f: &HirFunction,
    caps: SimdCapabilities,
) -> Vec<AcceptedLoop> {
    if !f.body.holds_loop() {
        return Vec::new();
    }

    // The exit door mints ids and locals: it mints into copies nobody keeps.
    let mut scratch_ids = NodeIdAllocator::new(0);
    let mut scratch_locals = f.locals.clone();
    let aliases = AliasMap::build(&f.body);
    let vectorizer = Vectorizer {
        ids: &mut scratch_ids,
        locals: &mut scratch_locals,
        function: f.id,
        counts: BufferCounts::of_function(f),
        aliases: &aliases,
        next_local: hir_passes::mint_seed(f),
        caps,
        fp_mode: f.fp_mode,
        rewrote: Changed::No,
    };

    let mut probe = Probe {
        vectorizer,
        found: Vec::new(),
    };
    probe.visit_block(&f.body);
    probe.found
}

struct Probe<'a> {
    vectorizer: Vectorizer<'a>,
    found: Vec<AcceptedLoop>,
}

/// Walked a block at a time: a counted `while` is read with the statement
/// before it, which a statement-level visit cannot see.
impl HirVisit for Probe<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        for (at, stmt) in block.stmts.iter().enumerate() {
            if let Some(anchor) = stmt.kind.as_loop().and_then(|l| l.anchor()) {
                if let Ok(rewrite) = self.vectorizer.try_vectorize_at(&block.stmts, at) {
                    let lanes = match rewrite.stmt.holds_float_vector() {
                        true => LaneKind::Float,
                        false => LaneKind::Integer,
                    };
                    self.found.push(AcceptedLoop { anchor, lanes });
                    continue;
                }
            }
            walk_hir_stmt(self, stmt);
        }

        if let Some(result) = &block.result {
            self.visit_expr(result);
        }
    }
}
