//! Result types for the informational analyses in
//! [`axle_sema::hir_analyses`].
//!
//! Defines the **shape** of every analysis output so [`HirProgram`]
//! can carry it on a typed field. Each result is produced by the
//! matching sema analysis (`purity`, `termination`, `loop_shape`, …)
//! and read by codegen to stamp the corresponding LLVM attribute.
//!
//! [`HirProgram`]: crate::HirProgram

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
/// `mustprogress`.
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

/// Loop shape hints for the unroller / vectoriser.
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
