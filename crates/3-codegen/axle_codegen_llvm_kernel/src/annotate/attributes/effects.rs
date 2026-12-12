//! The `memory(…)` summary, as LLVM packs it.
//!
//! R-09: a kernel-native spelling over LLVM's own three memory locations. A
//! back end maps its semantic effect onto this and owns the decision to skip
//! the attach entirely.

/// Per-location access kind, with LLVM `MemoryEffects` semantics:
/// the two low bits LLVM packs for each memory location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The location is never touched.
    None,
    /// The location is only read.
    Read,
    /// The location is only written.
    Write,
    /// The location is both read and written.
    ReadWrite,
}

impl Access {
    /// The 2-bit LLVM encoding (NoAccess=0, Read=1, Write=2, ReadWrite=3).
    fn bits(self) -> u64 {
        match self {
            Access::None => 0,
            Access::Read => 1,
            Access::Write => 2,
            Access::ReadWrite => 3,
        }
    }
}

/// The **four** memory locations LLVM's `memory(…)` attribute distinguishes,
/// each with its own [`Access`]. Packs to the operand of the `memory` enum
/// attribute; a back-end maps its semantic effect onto this and decides itself
/// whether an attach is worthwhile (LLVM's implicit default is full read-write
/// everywhere).
///
/// **The field order and the pack shifts are LLVM's location numbering
/// (`llvm/Support/ModRef.h`): `ArgMem=0`, `InaccessibleMem=1`, `ErrnoMem=2`,
/// `Other=3`, each a 2-bit field at bit `2*loc`.** `Other` (bit 6) is globals /
/// module state / captured pointers — the location an under-claim of which is a
/// silent miscompile (LLVM hoisting a store to a global across the call), so it
/// is a distinct field, never conflated with `errno`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryEffectSpec {
    /// Access to memory reachable through the function's pointer arguments
    /// (`ArgMem`, location 0).
    pub argmem: Access,
    /// Access to memory not accessible through any IR value — runtime-internal
    /// state, thread-locals (`InaccessibleMem`, location 1).
    pub inaccessible: Access,
    /// Access to `errno` (`ErrnoMem`, location 2). Distinct from `Other`: a
    /// libm call touches `errno` but no caller global.
    pub errno: Access,
    /// Access to any **other** memory — globals, module state, captured
    /// pointers (`Other`, location 3). An under-claim here lets LLVM reorder a
    /// global store across the call: a silent miscompile.
    pub other: Access,
}

impl MemoryEffectSpec {
    /// LLVM `MemoryEffects::toIntValue` encoding — each location's 2-bit access
    /// kind at bit `2*loc`:
    /// `argmem | (inaccessible << 2) | (errno << 4) | (other << 6)`.
    pub fn pack(self) -> u64 {
        self.argmem.bits()
            | (self.inaccessible.bits() << 2)
            | (self.errno.bits() << 4)
            | (self.other.bits() << 6)
    }
}
