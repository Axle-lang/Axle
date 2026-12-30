//! Control flow, as regions rather than blocks.
//!
//! Each is a shape a back end would otherwise assemble from `append` and
//! `cond_br`: open it, fill the arms, close it. All are `#[must_use]`, so a
//! region left open is a compile error and not a block without a terminator.

pub(crate) mod cond_branch;
pub(crate) mod counted_loop;
pub(crate) mod diamond;
pub(crate) mod fast_path;
pub(crate) mod loop_skeleton;
pub(crate) mod synth_fn;
pub(crate) mod tag_routes;
pub(crate) mod tag_switch;

pub use cond_branch::{
    CondBranch, CondBranchElse, CondBranchLabels, CondGuard, CondGuardLabels, GuardChain,
    GuardChainLabels, GuardedEdge, NullGuard, NullGuardLabels,
};
pub use counted_loop::{CountedLoop, CountedLoopLabels};
pub use fast_path::{FastPath, FastPathLabels};
pub use loop_skeleton::{LoopSkeleton, LoopSkeletonLabels};
pub use synth_fn::{SynthFn, SynthFnPlan};
pub use tag_routes::TagRoutes;
pub use tag_switch::{TagSwitch, TagSwitchLabels};
