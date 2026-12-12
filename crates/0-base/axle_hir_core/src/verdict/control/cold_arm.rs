//! Which arm of an `if` always leaves by a throw.

/// Which arm of an `if` is provably always-cold — leaves the enclosing
/// function via `throw`, or unconditionally calls a `cold` (always-throw)
/// function, on **every** path through that arm.
///
/// Stamped per-`if` (keyed by the condition node) into
/// `HirProgram::cold_if_arms` by
/// `axle_sema_passes::hir_analyses::cold_fn`, and read by codegen's
/// `stmt::if_stmt` lowering, which attaches a `!prof` `branch_weights`
/// node skewing the optimiser's block layout away from the cold arm.
///
/// Advisory only: the weight steers LLVM's layout / inlining heuristics
/// and never changes program semantics, so a wrong or missing value can
/// only pessimise, never miscompile.
///
/// `Neither` — the default, and the value when **both** arms or **no** arm is
/// cold — attaches no metadata (a branch with two cold arms gains nothing from
/// a weight).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColdArm {
    /// Neither arm is provably always-cold, or both are — no useful weight.
    #[default]
    Neither,
    /// The `then` block is provably always-cold; the false edge is hot.
    Then,
    /// The `else` arm is provably always-cold; the true edge is hot.
    Else,
}
