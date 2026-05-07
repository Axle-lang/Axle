//! Result types for the informational analyses in
//! [`axle_sema::hir_builder::analysis`].
//!
//! P0.4 of the optimisation refonte
//! (`.claude/audit/failures/AXLE_AUDIT_OPTIMISATION_COMPLET.md` §6.4)
//! introduces the **shape** of every analysis output so [`HirProgram`]
//! can carry them without churning later. Today every map starts
//! empty; the analyses themselves land in P4.1-P4.7 and consume /
//! populate these tables.
//!
//! [`HirProgram`]: crate::HirProgram

use crate::ids::FunctionId;

/// Memory effect summary for a function — drives `memory(...)` LLVM
/// attributes (audit 3.2.12-16). The variants mirror LLVM's
/// `MemoryEffects::Location`.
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
    /// Unknown / not analysed yet — codegen treats this as the
    /// conservative `memory(...)` (everything r/w).
    #[default]
    Unknown,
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

/// Per-function termination result — drives `willreturn` /
/// `mustprogress` (audit 3.2.17, 3.2.18).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TerminationInfo {
    /// `true` when every reachable path proves to terminate (no
    /// infinite loop, no unbounded recursion).
    pub will_return: bool,
    /// `true` when even non-terminating paths progress (forward
    /// progress is observable from the caller). Subset of
    /// `will_return`.
    pub must_progress: bool,
}

/// Pointer-equivalence classes per function — drives scoped
/// `!noalias` (audit 3.1.2). Currently a placeholder; the real
/// representation lands in P4.3 alongside the analysis.
#[derive(Debug, Default, Clone)]
pub struct AliasingMap;

/// Bitmask of "this parameter does not escape the call" per fn
/// (audit 3.2.10 — `nocapture`). One bit per `ParamId`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ParamEscapeMask(pub u64);

/// Bitmask of read/write per parameter (audit 3.2.3 —
/// `readonly`/`writeonly`). Two bits per `ParamId` packed into a
/// `u64`: `bit(2*i)` = reads, `bit(2*i + 1)` = writes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ParamMutationMask(pub u64);

impl ParamMutationMask {
    pub fn reads(self, idx: usize) -> bool {
        idx < 32 && (self.0 >> (2 * idx)) & 1 == 1
    }
    pub fn writes(self, idx: usize) -> bool {
        idx < 32 && (self.0 >> (2 * idx + 1)) & 1 == 1
    }
}

/// Loop shape hints for the unroller / vectoriser (audit 3.1.6 / 3.3.10).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LoopShapeInfo {
    /// `Some(n)` when the trip count is statically known.
    pub const_count: Option<u64>,
    /// `true` when the body only touches strided arrays via
    /// statically-aligned accesses.
    pub aligned_accesses: bool,
    /// `true` when iterations are independent (no loop-carried data
    /// dependency) → `!llvm.loop.parallel_accesses`.
    pub parallel: bool,
}

/// `()` placeholder used as the value type when an analysis only
/// needs to mark the absence of an input (e.g. devirtualisation
/// candidates default to "none known"). Kept as a named alias so
/// future P4.6 changes don't have to resound through HirProgram.
pub type DevirtCandidate = FunctionId;
