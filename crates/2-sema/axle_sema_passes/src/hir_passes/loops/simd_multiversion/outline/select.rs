//! Which loops of a body are hot, and finding one again by its anchor
//! (`HirLoop::anchor`, the node that names a loop within its function).
//!
//! A loop is hot when it already holds wide work, when the vectoriser
//! rewrites it on float lanes, or when it calls on every iteration a function
//! a switch enters: a float loop's copy gains the 256-bit register and the
//! fused multiply-add the copy's level contracts into, an integer loop's copy
//! gains only the width and is not worth a second body, and a loop calling an
//! entry pays that entry's switch and call each pass unless the loop is
//! entered once itself.
//!
//! An anchor is trusted only when it names one loop of the body: a loop whose
//! anchor another loop shares is not selected, since taking it again could
//! take the other one.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_block, walk_hir_block_mut, walk_hir_stmt, HirVisit, HirVisitMut};

use crate::hir_passes::loops::simd_multiversion::body_scan::BodyScan;

/// The node `stmt` is named by when it is a loop.
fn anchor_of(stmt: &HirStmt) -> Option<HirNodeId> {
    stmt.kind.as_loop().and_then(|l| l.anchor())
}

/// What makes a loop hot: the first of the three tests it passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HotBecause {
    /// The vectoriser rewrites it on float lanes at the copy's level.
    FloatLanes,
    /// It holds a vector of 256 bits or more, or an exact `fma`.
    WideWork,
    /// It calls this function, which a switch enters, on every iteration.
    CallsAnEntry(FunctionId),
}

/// One hot loop of a body.
pub(super) struct HotLoop {
    /// The node that names the loop in its function.
    pub(super) anchor: HirNodeId,
    pub(super) stmt: HirStmt,
    pub(super) because: HotBecause,
}

/// The outermost hot loops of a body, each with its anchor.
pub(in crate::hir_passes::loops::simd_multiversion) struct HotLoops<'p> {
    program: &'p HirProgram,
    accepted: HashSet<HirNodeId>,
    entered: &'p HashSet<FunctionId>,
    trusted: HashSet<HirNodeId>,
    found: Vec<HotLoop>,
}

impl<'p> HotLoops<'p> {
    /// The hot loops of `f` at the copy's level, in body order. `entered` are
    /// the functions a switch enters: a loop calling one is hot.
    pub(super) fn of(
        program: &'p HirProgram,
        f: &HirFunction,
        gaining: &[HirNodeId],
        entered: &'p HashSet<FunctionId>,
    ) -> Vec<HotLoop> {
        let mut hot = HotLoops {
            program,
            accepted: gaining.iter().copied().collect(),
            entered,
            trusted: unique_anchors(&f.body),
            found: Vec::new(),
        };
        hot.visit_block(&f.body);
        hot.found
    }

    /// The outermost loops of `f` the vectoriser rewrites on float lanes at
    /// the copy's level, in body order.
    pub(in crate::hir_passes::loops::simd_multiversion) fn accepted(
        f: &HirFunction,
        gaining: &[HirNodeId],
    ) -> Vec<(HirNodeId, HirStmt)> {
        let trusted = unique_anchors(&f.body);
        gaining
            .iter()
            .copied()
            .filter(|anchor| trusted.contains(anchor))
            .filter_map(|anchor| LoopFinder::find(&f.body, anchor).map(|stmt| (anchor, stmt)))
            .collect()
    }
}

impl HotLoops<'_> {
    /// Whether `f` is little more than its loops that hold wide work or call one
    /// of `entered` (not the float-lane loops, which `GainingLoops` counts):
    /// copied whole it costs about what those loops alone would, and spares the
    /// call a moved loop would add.
    pub(in crate::hir_passes::loops::simd_multiversion) fn wide_or_entering_loops_make_up_most_of(
        program: &HirProgram,
        f: &HirFunction,
        entered: &HashSet<FunctionId>,
    ) -> bool {
        let loops: usize = HotLoops::of(program, f, &[], entered)
            .iter()
            .map(|hot| statements_in(&hot.stmt))
            .sum();
        loops > 0 && !leaves_enough_around(f.body.stmt_count(), loops)
    }

    /// What makes the loop `stmt` hot, asked in the order of the tests so the
    /// costlier body walks run only when a cheaper one did not decide.
    fn why_hot(&self, anchor: HirNodeId, stmt: &HirStmt) -> Option<HotBecause> {
        if self.accepted.contains(&anchor) {
            return Some(HotBecause::FloatLanes);
        }

        let scan = BodyScan::of_stmt(stmt, self.program);
        match scan.gains {
            true => Some(HotBecause::WideWork),
            false => scan
                .first_entered_in_a_loop(self.entered)
                .map(HotBecause::CallsAnEntry),
        }
    }
}

impl HirVisit for HotLoops<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let trusted = anchor_of(stmt).filter(|anchor| self.trusted.contains(anchor));
        if let Some(anchor) = trusted {
            if let Some(because) = self.why_hot(anchor, stmt) {
                self.found.push(HotLoop {
                    anchor,
                    stmt: stmt.clone(),
                    because,
                });
                return;
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The statements of the outermost loops of `body`, each counted with its
/// nest: what a function holds besides its loops, read off the shape alone.
pub(in crate::hir_passes::loops::simd_multiversion) fn outermost_loop_sizes(
    body: &HirBlock,
) -> Vec<usize> {
    struct Outermost {
        sizes: Vec<usize>,
    }
    impl HirVisit for Outermost {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if anchor_of(stmt).is_some() {
                self.sizes.push(statements_in(stmt));
                return;
            }
            walk_hir_stmt(self, stmt);
        }
    }

    let mut outermost = Outermost { sizes: Vec::new() };
    outermost.visit_block(body);
    outermost.sizes
}

/// The anchors that name exactly one loop of `body`, at any depth.
fn unique_anchors(body: &HirBlock) -> HashSet<HirNodeId> {
    struct Census {
        seen: HashMap<HirNodeId, usize>,
    }
    impl HirVisit for Census {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let Some(anchor) = anchor_of(stmt) {
                *self.seen.entry(anchor).or_insert(0) += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }

    let mut census = Census {
        seen: HashMap::new(),
    };
    census.visit_block(body);
    census
        .seen
        .into_iter()
        .filter(|(_, count)| *count == 1)
        .map(|(anchor, _)| anchor)
        .collect()
}

/// Whether a body of `total` statements keeps enough of them outside a loop of
/// `inside` for moving the loop out to beat copying the whole function.
pub(in crate::hir_passes::loops::simd_multiversion) fn leaves_enough_around(
    total: usize,
    inside: usize,
) -> bool {
    total >= inside + limits::SIMD_LOOP_OUTLINE_MIN_SURROUNDING_STMTS
}

/// Statements in `stmt`, itself included, at every depth.
pub(in crate::hir_passes::loops::simd_multiversion) fn statements_in(stmt: &HirStmt) -> usize {
    struct Count {
        count: usize,
    }
    impl HirVisit for Count {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            self.count += 1;
            walk_hir_stmt(self, stmt);
        }
    }

    let mut count = Count { count: 0 };
    count.visit_stmt(stmt);
    count.count
}

/// Finds the loop `anchor` names, to read it or to take it out.
pub(super) struct LoopFinder {
    anchor: HirNodeId,
    replacement: Option<HirStmt>,
    found: Option<HirStmt>,
}

impl LoopFinder {
    /// A copy of the loop, read where it stands.
    ///
    /// Searched as [`Self::take`] searches: among the statements of a block. A
    /// loop this finds is therefore one `take` removes.
    pub(super) fn find(body: &HirBlock, anchor: HirNodeId) -> Option<HirStmt> {
        struct Search {
            anchor: HirNodeId,
            found: Option<HirStmt>,
        }
        impl HirVisit for Search {
            fn visit_block(&mut self, block: &HirBlock) {
                if self.found.is_some() {
                    return;
                }

                let here = block
                    .stmts
                    .iter()
                    .find(|stmt| anchor_of(stmt) == Some(self.anchor));
                match here {
                    Some(stmt) => self.found = Some(stmt.clone()),
                    None => walk_hir_block(self, block),
                }
            }
        }

        let mut search = Search {
            anchor,
            found: None,
        };
        search.visit_block(body);
        search.found
    }

    /// The integer literal `local` was declared with, when the statement just
    /// before the loop `anchor` names is that declaration and nothing runs in
    /// between: the value `local` holds as the loop starts.
    pub(super) fn seed_of(body: &HirBlock, anchor: HirNodeId, local: LocalId) -> Option<i128> {
        struct Seed {
            anchor: HirNodeId,
            local: LocalId,
            reached: bool,
            value: Option<i128>,
        }
        impl HirVisit for Seed {
            fn visit_block(&mut self, block: &HirBlock) {
                if self.reached {
                    return;
                }

                let at = block
                    .stmts
                    .iter()
                    .position(|stmt| anchor_of(stmt) == Some(self.anchor));
                if let Some(at) = at {
                    self.reached = true;
                    self.value = at
                        .checked_sub(1)
                        .and_then(|before| block.stmts.get(before))
                        .and_then(HirStmt::as_variable_decl)
                        .filter(|declaration| declaration.local == self.local)
                        .and_then(|declaration| declaration.init.as_ref())
                        .and_then(HirExpr::as_int_literal);
                    return;
                }
                walk_hir_block(self, block);
            }
        }

        let mut seed = Seed {
            anchor,
            local,
            reached: false,
            value: None,
        };
        seed.visit_block(body);
        seed.value
    }

    /// The loop itself, taken out of `body` with `replacement` left in its
    /// place.
    pub(super) fn take(
        body: &mut HirBlock,
        anchor: HirNodeId,
        replacement: HirStmt,
    ) -> Option<HirStmt> {
        let mut finder = LoopFinder {
            anchor,
            replacement: Some(replacement),
            found: None,
        };
        finder.visit_block(body);
        finder.found
    }
}

impl HirVisitMut for LoopFinder {
    fn visit_block(&mut self, block: &mut HirBlock) {
        if self.found.is_some() {
            return;
        }

        for stmt in &mut block.stmts {
            if anchor_of(stmt) == Some(self.anchor) {
                if let Some(replacement) = self.replacement.take() {
                    self.found = Some(std::mem::replace(stmt, replacement));
                }

                return;
            }
        }
        walk_hir_block_mut(self, block);
    }
}
