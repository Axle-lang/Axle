//! What a control construct can be observed to do.

mod branch_predictability;
mod cold_arm;
mod launch;
mod launch_joins;
mod loop_unroll;
mod monitor;
mod rethrow;
mod suspension;
mod trip_count;

pub use branch_predictability::BranchPredictability;
pub use cold_arm::ColdArm;
pub use launch::{SpawnResult, SpawnRuntime};
pub use launch_joins::LaunchJoins;
pub use loop_unroll::LoopUnrollDirective;
pub use monitor::MonitorExclusion;
pub use rethrow::Rethrow;
pub use suspension::SuspensionKind;
pub use trip_count::HirTripCount;
