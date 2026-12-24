//! What a control construct can be observed to do.

mod branch_predictability;
mod cold_arm;
mod frame_form;
mod launch;
mod launch_joins;
mod loop_unroll;
mod machine_form;
mod monitor;
mod rethrow;
mod suspension;
mod trip_count;

pub use branch_predictability::BranchPredictability;
pub use cold_arm::ColdArm;
pub use frame_form::{FrameForm, ProtectedScope, ShapeBlocker, StackReason, UnawaitableCall};
pub use launch::{DiscardedRelease, LentArguments, SpawnResult, SpawnRuntime};
pub use launch_joins::LaunchJoins;
pub use loop_unroll::LoopUnrollDirective;
pub use machine_form::MachineForm;
pub use monitor::MonitorExclusion;
pub use rethrow::Rethrow;
pub use suspension::SuspensionKind;
pub use trip_count::HirTripCount;
