//! L3-side glue mapping Axle's `MemoryEffect` onto the kernel's
//! position-independent [`MemoryEffectSpec`].
//!
//! Attaching an LLVM `memory(…)` attribute is the kernel's mechanism
//! ([`axle_codegen_kernel::annotate::apply_fn_memory_effect`]); the L0 kernel names
//! no Axle type. This shim carries the two facts that are the back-end's
//! to own: the mapping from the semantic [`MemoryEffect`] enum onto the
//! kernel's three-location spec, and the policy of *skipping* the attach
//! when the effect equals LLVM's implicit default (full read-write
//! everywhere). A `None` return tells the caller to stamp nothing so the
//! verifier keeps the conservative-but-correct default shape.

use axle_codegen_kernel::annotate::{Access, MemoryEffectSpec};
use axle_hir::analysis::MemoryEffect;

/// Map an Axle [`MemoryEffect`] onto the kernel [`MemoryEffectSpec`], or
/// `None` for the variants that map to LLVM's implicit default (full
/// read-write) and are better expressed by not attaching the attribute
/// at all.
///
/// The per-location encoding matches LLVM's `MemoryEffects::toIntValue` — the
/// four locations `argmem | (inaccessible << 2) | (errno << 4) | (other << 6)`,
/// each a 2-bit access kind (see [`MemoryEffectSpec`]). `other` (globals /
/// module state) is its own location: a whole-memory effect (`ReadOnly` /
/// `WriteOnly`) must set it, or LLVM would treat the function as not touching
/// globals and reorder a global store across the call.
pub(in crate::hir_codegen) fn memory_effect_spec(effect: MemoryEffect) -> Option<MemoryEffectSpec> {
    use MemoryEffect as M;
    // (argmem, inaccessible, errno, other)
    let (argmem, inaccessible, errno, other) = match effect {
        M::None => (Access::None, Access::None, Access::None, Access::None),
        // Whole-memory read / write — LLVM's `memory(read)` / `memory(write)`:
        // every location, INCLUDING `other` (globals), so a `ReadOnly` callee
        // is correctly modelled as reading global state.
        M::ReadOnly => (Access::Read, Access::Read, Access::Read, Access::Read),
        M::WriteOnly => (Access::Write, Access::Write, Access::Write, Access::Write),
        M::ArgMemRead => (Access::Read, Access::None, Access::None, Access::None),
        M::ArgMemWrite => (Access::Write, Access::None, Access::None, Access::None),
        M::InaccessibleMemRead => (Access::None, Access::Read, Access::None, Access::None),
        // argmem + inaccessible read-write, errno/other untouched — the
        // registrar shape (`axle_coro_create`): reads its frame argument,
        // writes the private task table, reaches no caller global/heap.
        M::ArgAndInaccessibleMem => (
            Access::ReadWrite,
            Access::ReadWrite,
            Access::None,
            Access::None,
        ),
        // Read-write on inaccessible memory alone — the allocator / thread /
        // syscall shape. Narrower than the default on three of the four
        // locations, which is the point of the variant: a caller's load of a
        // module global stays live across the call.
        M::InaccessibleMem => (Access::None, Access::ReadWrite, Access::None, Access::None),
        // Full read-write everywhere is LLVM's implicit default — attach
        // nothing so the verifier keeps the conservative shape.
        M::Unknown => return None,
    };
    Some(MemoryEffectSpec {
        argmem,
        inaccessible,
        errno,
        other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ReadOnly` reads all FOUR locations — `1 | (1<<2) | (1<<4) | (1<<6) =
    /// 85` — LLVM's `memory(read)`. Critically this includes `other` (bit 6,
    /// globals): a `ReadOnly` callee is modelled as reading global state, so a
    /// global store is never reordered across it.
    #[test]
    fn read_only_packs_to_all_locations_read() {
        let spec = memory_effect_spec(MemoryEffect::ReadOnly).expect("ReadOnly maps to a spec");
        assert_eq!(spec.pack(), 85);
        // The `other` (globals) location must be Read, not None — the bug this
        // encoding fixes was `other` landing on errnomem, leaving globals none.
        assert_eq!(spec.other, Access::Read);
    }

    /// `InaccessibleMemRead` touches only inaccessible memory —
    /// `1 << 2 = 4` — strictly narrower than `ReadOnly`.
    #[test]
    fn inaccessible_mem_read_packs_to_inaccessible_only() {
        let spec = memory_effect_spec(MemoryEffect::InaccessibleMemRead)
            .expect("InaccessibleMemRead maps to a spec");
        assert_eq!(spec.pack(), 4);
    }

    /// `InaccessibleMem` touches inaccessible memory read-write and nothing else
    /// — `3 << 2 = 12`. What matters is that it maps to a spec **at all**: one
    /// location out of four is narrower than LLVM's default, so a `None` here
    /// discards the whole lever.
    #[test]
    fn inaccessible_mem_packs_to_inaccessible_readwrite() {
        let spec = memory_effect_spec(MemoryEffect::InaccessibleMem)
            .expect("InaccessibleMem maps to a spec — it is narrower than the default");
        assert_eq!(spec.pack(), 12);
        assert_eq!(spec.other, Access::None);
    }

    /// `Unknown` is the one genuinely default-equivalent variant: the caller
    /// skips the attach so no redundant `memory(…)` restates LLVM's default.
    #[test]
    fn unknown_effect_is_skipped() {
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
