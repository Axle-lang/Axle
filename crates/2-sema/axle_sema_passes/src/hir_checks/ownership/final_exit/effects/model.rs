//! The words the walk and the solver share: the storages and the releases of a
//! body, and what one node does to them.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};

use super::super::solve::Finding;

/// The place of a body that makes one storage, numbered in walk order.
///
/// Minted here and not read off the node: a node a pass wrote carries no
/// identity of its own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in super::super) struct SiteId(usize);

/// One release statement of a body, numbered in walk order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in super::super) struct ReleaseId(usize);

/// A place of the source, for whoever reads the report.
#[derive(Clone, Copy)]
pub(in super::super) struct Place {
    /// The expression that makes the storage; a release is a statement, which
    /// carries no id.
    pub(in super::super) node: Option<HirNodeId>,
    pub(in super::super) span: Span,
}

/// Where a body makes and releases storage.
#[derive(Default)]
pub(in super::super) struct Places {
    sites: Vec<Place>,
    releases: Vec<Place>,
}

impl Places {
    pub(in super::super) fn site_count(&self) -> usize {
        self.sites.len()
    }

    /// Where `finding` is.
    pub(in super::super) fn of(&self, finding: Finding) -> Option<Place> {
        match finding {
            Finding::NeverReleased { site } => self.sites.get(site.0),
            Finding::ReleasedTwice { release } => self.releases.get(release.0),
        }
        .copied()
    }
}

impl Places {
    /// Number a storage made by the expression `node`.
    pub(super) fn site(&mut self, node: HirNodeId, span: Span) -> SiteId {
        let site = SiteId(self.sites.len());
        self.sites.push(Place {
            node: Some(node),
            span,
        });
        site
    }

    /// Number a release statement.
    pub(super) fn release(&mut self, span: Span) -> ReleaseId {
        let release = ReleaseId(self.releases.len());
        self.releases.push(Place { node: None, span });
        release
    }
}

/// One thing a node does.
pub(in super::super) enum Effect {
    /// `name` holds what `site` makes.
    Make { name: LocalId, site: SiteId },
    /// `name` holds what `of` holds.
    Copy { name: LocalId, of: LocalId },
    /// `name` holds nothing followed.
    Clear { name: LocalId },
    /// What `name` holds is released.
    Release { name: LocalId, release: ReleaseId },
    /// What `name` holds is given away.
    HandOver { name: LocalId },
    /// One of these runs.
    OneOf { arms: Vec<Vec<Effect>> },
}

/// What one node does, and how control leaves it.
pub(in super::super) struct NodeEffects {
    pub(in super::super) effects: Vec<Effect>,
    pub(in super::super) leaves: Leaves,
}

/// How control leaves a node that ends the body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Leaves {
    /// By a `return`, or by running off the end.
    Normally,
    /// By raising. What it owes then is in the replay list of the raise, which
    /// this walk does not read.
    Raising,
}
