//! The effects of a body, carried along its flow graph and read by the
//! final-release engine.
//!
//! Entry: the graph and what each node does. Exit: the [`Finding`]s, or `None`
//! when the solve did not settle and nothing may be said.

use std::collections::BTreeSet;

use axle_hir_core::ids::LocalId;

use axle_sema_kernel::dataflow::lattice::Lattice;
use axle_sema_kernel::dataflow::{arriving_at, solve_forward, FixpointSpec, ForwardPlan};
use axle_sema_kernel::error::defaults;
use axle_sema_kernel::graph::build::BuiltCfg;
use axle_sema_ownership::{EndCheck, FinalReleases, ReleaseCheck};

use super::effects::{Effect, Leaves, NodeEffects, ReleaseId, SiteId};

/// How often the standing of one storage can climb: each of the four things
/// that may have happened to it is added once.
const STANDING_HEIGHT: usize = 4;

/// Something the body does on every path that reaches the point.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Finding {
    /// The storage is made, and no path ever gives it back.
    NeverReleased { site: SiteId },
    /// The statement releases what every path released before it.
    ReleasedTwice { release: ReleaseId },
}

/// How much a body gives the solver to follow.
#[derive(Clone, Copy)]
pub(super) struct Extent {
    pub(super) names: usize,
    pub(super) sites: usize,
}

impl Extent {
    /// The most times the state of one node can climb: each name may come to
    /// hold each storage, or something else, and each standing may widen.
    fn height(self) -> u32 {
        let holdings = self.names.saturating_mul(self.sites.saturating_add(1));
        let standings = self.sites.saturating_mul(STANDING_HEIGHT);
        let height = holdings.saturating_add(standings).saturating_add(1);
        u32::try_from(height).unwrap_or(u32::MAX)
    }
}

/// The engine's state at a point, with the top the solver asks for.
#[derive(Clone, PartialEq)]
enum AtPoint {
    Told(FinalReleases<LocalId, SiteId>),
    /// Anything may have happened.
    Anything,
}

impl Lattice for AtPoint {
    fn bottom() -> Self {
        Self::Told(FinalReleases::unreached())
    }

    fn top() -> Self {
        Self::Anything
    }

    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Told(one), Self::Told(two)) => Self::Told(one.join(two)),
            (Self::Anything, _) | (_, Self::Anything) => Self::Anything,
        }
    }

    fn le(&self, other: &Self) -> bool {
        match (self, other) {
            (_, Self::Anything) => true,
            (Self::Anything, Self::Told(_)) => false,
            (Self::Told(one), Self::Told(two)) => one.is_within(two),
        }
    }
}

/// What the body `cfg` draws does wrong on every path, or `None` when the solve
/// did not settle.
pub(super) fn findings(cfg: &BuiltCfg<NodeEffects>, extent: Extent) -> Option<BTreeSet<Finding>> {
    let plan = ForwardPlan {
        entry: AtPoint::Told(FinalReleases::at_entry()),
        init: AtPoint::bottom(),
        meet: |_node: usize, arriving: &[(usize, AtPoint)]| {
            arriving
                .iter()
                .fold(AtPoint::bottom(), |all, (_, state)| all.join(state))
        },
        // A finite-height lattice: the join is its own widening.
        widen: |_node: usize, previous: &AtPoint, candidate: &AtPoint| previous.join(candidate),
        transfer: |node: usize, entering: &AtPoint| {
            let mut state = entering.clone();
            if let (AtPoint::Told(told), Some(effects)) = (&mut state, cfg.nodes().get(node)) {
                run(&effects.effects, told, &mut |_| {});
            }
            state
        },
        spec: FixpointSpec {
            lattice_height: extent.height(),
            latency_cap: None,
            widen_delay: defaults::WIDEN_DELAY,
        },
    };
    let settled = solve_forward(cfg, &plan).trusted()?;

    let mut found = BTreeSet::new();
    for (node, effects) in cfg.nodes().iter().enumerate() {
        let AtPoint::Told(mut state) = arriving_at(cfg, &plan, &settled, node) else {
            continue;
        };
        run(&effects.effects, &mut state, &mut |finding| {
            found.insert(finding);
        });
        if cfg.exits().contains(&node) && effects.leaves == Leaves::Normally {
            found.extend(left_owed(&state));
        }
    }
    Some(found)
}

/// Tell `state` what happens, in order, and `report` what is wrong with it.
/// A point no path reaches does nothing.
fn run(
    effects: &[Effect],
    state: &mut FinalReleases<LocalId, SiteId>,
    report: &mut dyn FnMut(Finding),
) {
    if !state.is_reached() {
        return;
    }
    for effect in effects {
        match effect {
            Effect::Make { name, site } => match state.make(*name, *site) {
                EndCheck::Leaked => report(Finding::NeverReleased { site: *site }),
                EndCheck::Settled | EndCheck::Unproven => {}
            },
            Effect::Copy { name, of } => state.copy(*name, of),
            Effect::Clear { name } => state.clear(name),
            Effect::HandOver { name } => state.hand_over(name),
            Effect::Release { name, release } => match state.release(name) {
                Some(ReleaseCheck::Second) => report(Finding::ReleasedTwice { release: *release }),
                Some(ReleaseCheck::First | ReleaseCheck::Unproven) | None => {}
            },
            Effect::OneOf { arms } => {
                let entering = state.clone();
                *state = FinalReleases::unreached();
                for arm in arms {
                    let mut taken = entering.clone();
                    run(arm, &mut taken, report);
                    *state = state.join(&taken);
                }
            }
        }
    }
}

/// The storages a body that ends in `state` never gave back.
fn left_owed(state: &FinalReleases<LocalId, SiteId>) -> impl Iterator<Item = Finding> + '_ {
    state.at_end().filter_map(|(site, end)| match end {
        EndCheck::Leaked => Some(Finding::NeverReleased { site: *site }),
        EndCheck::Settled | EndCheck::Unproven => None,
    })
}
