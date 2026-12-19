//! The owned allocation sites of one function body, and the verdicts a site's
//! tier or position fixes without a producer's proof.
//!
//! # Pipeline role
//!
//! The decision table is closed against these sites, so the set is read from
//! the body before the walk rewrites it, by the allocation each node makes: an
//! object on the heap, in the frame, in an arena or under a count, and an array
//! buffer in any tier. A headerless literal (`[a, b]`) is a value in its frame
//! slot and a string or array concatenation is released by the string and array
//! discipline, so neither is a site.
//!
//! # Entry / exit invariants
//!
//! Entry: the body as `drop_insertion` receives it. Exit: each site with the
//! tier it was routed to and whether a `let` binds it. A site whose tier
//! reclaims it, a counted site, and a heap site read in place (an argument, a
//! returned value, a branch arm) are decided by [`AllocationSite::residual`],
//! the last from what its position recorded of where it goes; a heap site a
//! `let` binds is decided by the walk's declaration handling, and stays open
//! when that handling files nothing for it.

use std::collections::{BTreeSet, HashMap};

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::{AllocEscape, HirAllocStrategy, LeakReason};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_ownership::decide::ReclaimingTier;

use super::facts::{counted_site, leaked_site, tier_site};
use super::heap_site::HeapSite;
use super::SiteFacts;
use crate::hir_analyses::alloc_routing::array_buffer_strategy;
use crate::hir_passes::memory::drop_insertion::bindings::departure_kinds::{
    InPlace, RecordedDepartures,
};

/// Where an allocation lives, as far as its release is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum SiteTier {
    /// An object on the heap, with the verdict the escape analysis stamped.
    HeapObject {
        /// The stamped verdict.
        escape: AllocEscape,
    },
    /// An array buffer a scope releases: the libc or huge tier.
    HeapBuffer,
    /// A slot of the allocating frame.
    Frame,
    /// The arena the frame rewinds.
    Arena,
    /// A refcounted block.
    Counted,
}

/// Whether a `let` binds the allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum SitePosition {
    /// The initialiser of a binding, seen through widening casts.
    Bound,
    /// Read in place: an argument, a returned value, a stored value, a branch arm.
    InPlace,
}

/// One allocation node.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct AllocationSite {
    /// The allocation node.
    pub(in super::super) id: HirNodeId,
    /// Where the diagnostic points.
    pub(in super::super) span: Span,
    /// The tier it lives in.
    pub(in super::super) tier: SiteTier,
    /// Whether a `let` binds it.
    pub(in super::super) position: SitePosition,
}

impl AllocationSite {
    /// The facts of a site whose verdict the tier or the position fixes, or
    /// `None` when a producer owes the proof: a heap site a `let` binds.
    ///
    /// `in_place` is what the site's position recorded of where its value
    /// goes. A value written into a parameter's name is the frame's through the
    /// entry binding that name is given, whatever the stamp says of the slot; a
    /// store that binding cannot release files its own verdict first. A buffer
    /// carries no stamp: written into a name that stays, it is the frame's as a
    /// bound buffer is; with no position at all no name holds it, a declared
    /// leak; anywhere else it leaves by what its position recorded.
    pub(in super::super) fn residual(&self, in_place: &InPlace) -> Option<SiteFacts> {
        let in_frame = || HeapSite::in_place(self.id, AllocEscape::Confined, in_place.departures());
        match (self.tier, self.position, in_place) {
            (SiteTier::Frame, _, _) => Some(tier_site(ReclaimingTier::FrameSlot)),
            (SiteTier::Arena, _, _) => Some(tier_site(ReclaimingTier::ArenaRewind)),
            (SiteTier::Counted, _, _) => Some(counted_site()),
            (SiteTier::HeapObject { .. } | SiteTier::HeapBuffer, SitePosition::Bound, _) => None,
            (
                SiteTier::HeapObject { .. } | SiteTier::HeapBuffer,
                SitePosition::InPlace,
                InPlace::WrittenIntoParameter,
            ) => Some(in_frame().facts()),
            (SiteTier::HeapObject { escape }, SitePosition::InPlace, _) => {
                Some(HeapSite::in_place(self.id, escape, in_place.departures()).facts())
            }
            (SiteTier::HeapBuffer, SitePosition::InPlace, InPlace::Unplaced) => {
                Some(leaked_site(LeakReason::UnnamedTemporary))
            }
            (
                SiteTier::HeapBuffer,
                SitePosition::InPlace,
                InPlace::WrittenInto(RecordedDepartures::Unrecorded),
            ) => Some(in_frame().facts()),
            (
                SiteTier::HeapBuffer,
                SitePosition::InPlace,
                InPlace::Departs(_) | InPlace::WrittenInto(_),
            ) => {
                let leaving =
                    HeapSite::in_place(self.id, AllocEscape::Escapes, in_place.departures());
                Some(leaving.facts())
            }
        }
    }
}

/// The allocation sites of one body.
#[derive(Debug, Default)]
pub(in super::super) struct AllocationSites {
    sites: Vec<AllocationSite>,
}

impl AllocationSites {
    /// The sites `body` allocates at.
    pub(in super::super) fn of(body: &HirBlock) -> Self {
        let mut scan = SiteScan::default();
        scan.visit_block(body);
        let sites = scan
            .found
            .into_iter()
            .map(|(id, span, tier)| AllocationSite {
                id,
                span,
                tier,
                position: match scan.bound.contains(&id) {
                    true => SitePosition::Bound,
                    false => SitePosition::InPlace,
                },
            })
            .collect();
        Self { sites }
    }

    /// The sites, in the order the body reaches them.
    pub(in super::super) fn iter(&self) -> impl Iterator<Item = &AllocationSite> {
        self.sites.iter()
    }

    /// The distinct allocation nodes.
    pub(in super::super) fn ids(&self) -> BTreeSet<HirNodeId> {
        self.sites.iter().map(|site| site.id).collect()
    }

    /// Where the diagnostic for `id` points.
    pub(in super::super) fn spans(&self) -> HashMap<HirNodeId, Span> {
        self.sites.iter().map(|site| (site.id, site.span)).collect()
    }
}

impl SiteTier {
    /// The tier `expr` allocates in, or `None` when it allocates no owned
    /// storage.
    pub(in super::super) fn of(expr: &HirExpr) -> Option<Self> {
        if let HirExprKind::HeapAlloc(alloc) = &expr.kind {
            return Some(SiteTier::HeapObject {
                escape: alloc.escape,
            });
        }
        if let HirExprKind::StackAlloc(_) = &expr.kind {
            return Some(SiteTier::Frame);
        }
        if let HirExprKind::ArenaAlloc(_) = &expr.kind {
            return Some(SiteTier::Arena);
        }
        if let HirExprKind::SharedAlloc(_) = &expr.kind {
            return Some(SiteTier::Counted);
        }
        let strategy = array_buffer_strategy(expr)?;
        Some(match strategy {
            HirAllocStrategy::StackAlloca => SiteTier::Frame,
            HirAllocStrategy::ArenaBump => SiteTier::Arena,
            HirAllocStrategy::SharedAlloc => SiteTier::Counted,
            HirAllocStrategy::LibcZeroed
            | HirAllocStrategy::HugeZeroed
            | HirAllocStrategy::LibcUnzeroed
            | HirAllocStrategy::HugeUnzeroed
            | HirAllocStrategy::StdlibFfiHandle => SiteTier::HeapBuffer,
        })
    }
}

/// Collects every allocation node and the nodes a `let` binds.
#[derive(Default)]
struct SiteScan {
    found: Vec<(HirNodeId, Span, SiteTier)>,
    bound: BTreeSet<HirNodeId>,
}

impl HirVisit for SiteScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.bound.insert(init.peel_casts().id);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(tier) = SiteTier::of(expr) {
            self.found.push((expr.id, expr.span, tier));
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_ownership::decide::{decide, ReleaseOwner};

    use super::*;
    use crate::tests;

    const NODE: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
fn take(own n : Node) : i32 { return n.v; }
";

    fn sites_of(source: &str, function: &str) -> Vec<AllocationSite> {
        let program = tests::analyze_code_uninlined(&format!("{NODE}{source}"));
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        AllocationSites::of(&f.body).iter().copied().collect()
    }

    fn site(tier: SiteTier, position: SitePosition) -> AllocationSite {
        AllocationSite {
            id: HirNodeId::new(1),
            span: Span::dummy(),
            tier,
            position,
        }
    }

    #[test]
    fn test_sites_a_binding_initialiser_is_bound_and_a_branch_arm_is_read_in_place() {
        let sites = sites_of(
            "fn run(c : bool) : Node {
    let a = new Node(1);
    return c ? new Node(2) : a;
}",
            "run",
        );
        let positions: Vec<SitePosition> = sites.iter().map(|site| site.position).collect();
        assert!(positions.contains(&SitePosition::Bound));
        assert!(positions.contains(&SitePosition::InPlace));
    }

    #[test]
    fn test_sites_a_bound_heap_site_has_no_residual_verdict() {
        let heap = SiteTier::HeapObject {
            escape: AllocEscape::Escapes,
        };
        let unplaced = InPlace::Unplaced;
        assert!(site(heap, SitePosition::Bound)
            .residual(&unplaced)
            .is_none());
        assert!(site(heap, SitePosition::InPlace)
            .residual(&unplaced)
            .is_some());
        assert!(site(SiteTier::HeapBuffer, SitePosition::Bound)
            .residual(&unplaced)
            .is_none());
    }

    #[test]
    fn test_sites_each_tier_that_reclaims_states_its_own_owner() {
        let owner = |tier| {
            let facts = site(tier, SitePosition::InPlace)
                .residual(&InPlace::Unplaced)
                .expect("a tier decides its own site");
            decide(&facts).normal
        };
        assert_eq!(
            owner(SiteTier::Frame),
            ReleaseOwner::TierReclaims {
                tier: ReclaimingTier::FrameSlot
            }
        );
        assert_eq!(
            owner(SiteTier::Arena),
            ReleaseOwner::TierReclaims {
                tier: ReclaimingTier::ArenaRewind
            }
        );
        assert_eq!(owner(SiteTier::Counted), ReleaseOwner::Counted);
    }
}
