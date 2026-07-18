//! L3-side glue mapping Axle's `MemoryEffect` onto the kernel's
//! position-independent [`MemoryEffectSpec`].
//!
//! Attaching an LLVM `memory(…)` attribute is the kernel's mechanism
//! ([`axle_codegen_kernel::apply_fn_memory_effect`]); the L0 kernel names
//! no Axle type. This shim carries the two facts that are the back-end's
//! to own: the mapping from the semantic [`MemoryEffect`] enum onto the
//! kernel's three-location spec, and the policy of *skipping* the attach
//! when the effect equals LLVM's implicit default (full read-write
//! everywhere). A `None` return tells the caller to stamp nothing so the
//! verifier keeps the conservative-but-correct default shape.

use axle_codegen_kernel::{Access, MemoryEffectSpec};
use axle_hir::analysis::MemoryEffect;

/// Map an Axle [`MemoryEffect`] onto the kernel [`MemoryEffectSpec`], or
/// `None` for the variants that map to LLVM's implicit default (full
/// read-write) and are better expressed by not attaching the attribute
/// at all.
///
/// The per-location encoding matches LLVM's `MemoryEffects::toIntValue`
/// (`argmem | (inaccessible << 2) | (other << 4)`, each location a 2-bit
/// access kind), so the operand [`MemoryEffectSpec::pack`] produces is
/// byte-identical to the previous open-coded pack.
pub(in crate::hir_codegen) fn memory_effect_spec(effect: MemoryEffect) -> Option<MemoryEffectSpec> {
    use MemoryEffect as M;
    let (argmem, inaccessible, other) = match effect {
        M::None => (Access::None, Access::None, Access::None),
        M::ReadOnly => (Access::Read, Access::Read, Access::Read),
        M::WriteOnly => (Access::Write, Access::Write, Access::Write),
        M::ArgMemRead => (Access::Read, Access::None, Access::None),
        M::ArgMemWrite => (Access::Write, Access::None, Access::None),
        M::InaccessibleMemRead => (Access::None, Access::Read, Access::None),
        // argmem + inaccessible read-write, `other` untouched — the
        // registrar shape (`axle_coro_create`): reads its frame argument,
        // writes the private task table, reaches no caller global/heap.
        M::ArgAndInaccessibleMem => (Access::ReadWrite, Access::ReadWrite, Access::None),
        // Full read-write everywhere is LLVM's implicit default — attach
        // nothing so the verifier keeps the conservative shape.
        M::InaccessibleMem | M::Unknown => return None,
    };
    Some(MemoryEffectSpec {
        argmem,
        inaccessible,
        other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ReadOnly` maps to Read in all three locations — `1 | (1<<2) |
    /// (1<<4) = 21`, the operand the runtime pollers rely on.
    #[test]
    fn read_only_packs_to_all_locations_read() {
        let spec = memory_effect_spec(MemoryEffect::ReadOnly).expect("ReadOnly maps to a spec");
        assert_eq!(spec.pack(), 21);
    }

    /// `InaccessibleMemRead` touches only inaccessible memory —
    /// `1 << 2 = 4` — strictly narrower than `ReadOnly`.
    #[test]
    fn inaccessible_mem_read_packs_to_inaccessible_only() {
        let spec = memory_effect_spec(MemoryEffect::InaccessibleMemRead)
            .expect("InaccessibleMemRead maps to a spec");
        assert_eq!(spec.pack(), 4);
    }

    /// The default-equivalent variants return `None` so the caller skips
    /// the attach entirely (no redundant `memory(…)` over LLVM's default).
    #[test]
    fn default_equivalent_variants_are_skipped() {
        assert_eq!(memory_effect_spec(MemoryEffect::InaccessibleMem), None);
        assert_eq!(memory_effect_spec(MemoryEffect::Unknown), None);
    }

    /// `ArgAndInaccessibleMem` touches argmem (3) and inaccessible (3 << 2)
    /// read-write, `other` untouched — `3 | 12 = 15`, the registrar summary
    /// `axle_coro_create` carries so a caller global stays live across it.
    #[test]
    fn arg_and_inaccessible_mem_packs_to_argmem_and_inaccessible_readwrite() {
        let spec = memory_effect_spec(MemoryEffect::ArgAndInaccessibleMem)
            .expect("ArgAndInaccessibleMem maps to a spec");
        assert_eq!(spec.pack(), 15);
    }
}
