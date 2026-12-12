//! Diagnostics for a build whose pieces disagree about the target.

use axle_common::SimdCapabilities;

/// The program was planned for SIMD capabilities the emitting target lacks.
///
/// Both sets are shown so the fix is visible: the driver's target, CPU and
/// feature flags either widen to cover the plan, or the plan narrows.
pub fn planned_simd_exceeds_target(planned: SimdCapabilities, offered: SimdCapabilities) -> String {
    format!(
        "the program was planned for SIMD capabilities [{planned}] but the target offers only \
         [{offered}]; pass the same target, CPU and features to analysis and to codegen"
    )
}
