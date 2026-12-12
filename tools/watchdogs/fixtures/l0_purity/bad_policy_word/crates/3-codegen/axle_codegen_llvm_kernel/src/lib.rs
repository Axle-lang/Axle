//! Mechanism only: the second kernel the gate resolves, kept clean so a fixture
//! fails for the one violation it plants and never for a missing kernel.

/// Widen an opaque value id's bound.
pub fn widen(value: u32) -> u32 {
    value + 1
}
