//! Result types for the informational analyses in
//! `axle_sema_passes::hir_analyses`.
//!
//! Defines the **shape** of every analysis output that `HirProgram`
//! carries in a side table of its own: the per-function memory-effect
//! / purity summary (`purity`) and the termination summary
//! (`termination`), each read by codegen to stamp the corresponding
//! LLVM function attribute. An analysis whose result is a flag or a
//! payload belonging to one node stamps that node directly and
//! defines no result type here.

/// Memory effect summary for a function — drives `memory(...)` LLVM
/// attributes. Each variant names a location × access combination that
/// codegen packs as LLVM's `MemoryEffects::toIntValue`
/// (`attr/api.rs::pack_memory_effect`); the variants are not a 1:1
/// mirror of `MemoryEffects::Location` (which carries only the location
/// axis — `ArgMem` / `InaccessibleMem` / `Other` — not the access axis).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum MemoryEffect {
    /// `memory(none)` — pure function, no reads / writes.
    None,
    /// `memory(read)` — only reads memory; no observable mutation.
    ReadOnly,
    /// `memory(write)` — only writes memory; doesn't observe its own
    /// reads (rare).
    WriteOnly,
    /// `memory(argmem: read)` — reads only via parameters.
    ArgMemRead,
    /// `memory(argmem: write)` — writes only via parameters.
    ArgMemWrite,
    /// `memory(inaccessiblemem: rw)` — touches state outside the
    /// caller's reach (allocators, threads, syscalls).
    InaccessibleMem,
    /// `memory(inaccessiblemem: read)` — only *observes* state outside
    /// the caller's reach, and touches nothing the caller can name.
    /// Distinct from [`Self::ReadOnly`] on the location axis: a reader of
    /// inaccessible state clobbers no caller-visible memory at all, so
    /// loads of module globals stay live across the call. The shape of a
    /// runtime query that takes no pointer and reports on allocator-private
    /// bookkeeping.
    InaccessibleMemRead,
    /// `memory(argmem: readwrite, inaccessiblemem: readwrite)` — touches
    /// its pointer arguments and allocator-private state, and **nothing on
    /// the `other` location** (no module global, no caller heap it did not
    /// receive as an argument). The shape of a runtime registrar like
    /// `axle_coro_create`: it reads the frame passed to it and writes the
    /// private task table, but runs no user code, so a load of a caller
    /// global stays live across it. It must NOT be used for a helper that
    /// drives user code (`axle_coro_await`), which can reach `other`
    /// memory through the coroutines it resumes.
    ArgAndInaccessibleMem,
    /// Unknown / not analysed yet — codegen treats this as the
    /// conservative `memory(...)` (everything r/w).
    #[default]
    Unknown,
}

impl MemoryEffect {
    /// Whether a function with this summary writes no memory at all — the
    /// read-shaped variants and `None`. Exhaustive, so a new variant must be
    /// classified: a wrongly excluded one only costs an optimisation, a wrongly
    /// admitted one lets a consumer look through a write.
    pub fn writes_nothing(self) -> bool {
        match self {
            MemoryEffect::None
            | MemoryEffect::ReadOnly
            | MemoryEffect::ArgMemRead
            | MemoryEffect::InaccessibleMemRead => true,
            MemoryEffect::WriteOnly
            | MemoryEffect::ArgMemWrite
            | MemoryEffect::InaccessibleMem
            | MemoryEffect::ArgAndInaccessibleMem
            | MemoryEffect::Unknown => false,
        }
    }
}

/// Per-function purity result. Currently just wraps [`MemoryEffect`]
/// plus a few orthogonal flags; later phases extend with
/// thread-safety and side-effect categorisation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PurityInfo {
    pub memory_effect: MemoryEffect,
    pub no_free: bool,
    pub no_sync: bool,
}

impl PurityInfo {
    /// Whether a call writes no memory and frees none — the proof a write
    /// summary is floored by. `no_free` is the other half because the memory
    /// effect composes a callee's *reads*, while the free-ness of a nested
    /// callee travels only as `no_free`.
    pub fn writes_nothing_and_frees_nothing(&self) -> bool {
        self.memory_effect.writes_nothing() && self.no_free
    }
}

/// Per-function termination result — drives `mustprogress`.
///
/// `will_return` is not LLVM's `willreturn`. Every path it proves ends, but a
/// path may end in a trap — a bounds or refcount check calling a `noreturn`
/// abort — and `willreturn` makes reaching one undefined, which licenses LLVM
/// to delete the check. So the attribute is never stamped from it: LLVM infers
/// `willreturn` where no trap is reachable, since the abort entry points do not
/// carry it. `must_progress` has the same reach on a function that writes no
/// memory, where LLVM reads it as `willreturn`, so codegen stamps it only on a
/// function that may write.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TerminationInfo {
    /// `true` when every reachable path ends — returns or traps (no infinite
    /// loop, no unbounded recursion). The callee gate of `must_progress`.
    pub will_return: bool,
    /// `true` when even non-terminating paths progress (forward
    /// progress is observable from the caller). Wider than
    /// `will_return`: a counted loop whose bound is proven keeps it.
    pub must_progress: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_effect_writes_nothing_admits_exactly_the_read_shaped_variants() {
        for effect in [
            MemoryEffect::None,
            MemoryEffect::ReadOnly,
            MemoryEffect::ArgMemRead,
            MemoryEffect::InaccessibleMemRead,
        ] {
            assert!(effect.writes_nothing(), "{effect:?}");
        }
        for effect in [
            MemoryEffect::WriteOnly,
            MemoryEffect::ArgMemWrite,
            MemoryEffect::InaccessibleMem,
            MemoryEffect::ArgAndInaccessibleMem,
            MemoryEffect::Unknown,
        ] {
            assert!(!effect.writes_nothing(), "{effect:?}");
        }
    }
}
