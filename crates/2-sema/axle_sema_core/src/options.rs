//! What a caller asks of a run, as the choices both halves of the analysis read.
//!
//! Entry: the caller's request. Exit: one two- or three-variant enum per
//! choice, read by the lowering (which keeps source shapes or not) and by the
//! pass pipeline (which gates its tables on them). Each is a value, never a
//! positional `bool`.

/// Whether the trivial-function inliner runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrivialInlining {
    /// Calls are replaced by their substituted bodies.
    Enabled,
    /// `Call` shapes survive.
    Disabled,
}

impl TrivialInlining {
    /// Whether the inliner runs.
    pub fn is_enabled(self) -> bool {
        self == Self::Enabled
    }
}

/// Who reads the HIR the run produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HirDestination {
    /// Code is emitted from it: it is rewritten into the shapes codegen lowers.
    #[default]
    Codegen,
    /// An editor resolves source positions on it: it keeps the shapes and spans
    /// the user wrote.
    Editor,
}

impl HirDestination {
    /// Whether code is emitted from the HIR.
    pub fn emits_code(self) -> bool {
        self == Self::Codegen
    }
}

/// What becomes of a body the program's entry point cannot reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnreachedBodies {
    /// Every body is analysed and emitted. The default, and what an inspection
    /// wants: `--emit=llvm` shows a function whether or not `main` calls it.
    #[default]
    Kept,
    /// The bodies no run can reach are dropped, so a build is paid for the
    /// program and not its dependencies. What a binary wants: it would not
    /// contain them anyway.
    ///
    /// The crate being built is judged whole: its unreached bodies go after
    /// the checks. A dependency's go before them, so a dependency is judged
    /// whole only by a build of its own.
    Dropped,
    /// Every unreached body goes before the checks, the built crate's too.
    ///
    /// A guard's setting, not a build's: over a program of one crate it
    /// holds the claim the dependency pruning rests on, that no step after
    /// the pruning calls a body it dropped.
    DroppedBeforeChecks,
}

/// Whether the optional passes, transforms and analyses alike, run at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionalPasses {
    /// Every optional pass the pipeline config selects.
    Enabled,
    /// The `-O0` floor: only the work the program's correctness depends on.
    Floor,
}

impl OptionalPasses {
    /// The level a caller holding a yes/no answer from the optimisation level
    /// asks for.
    pub fn from_transforms_enabled(enabled: bool) -> Self {
        match enabled {
            true => Self::Enabled,
            false => Self::Floor,
        }
    }

    /// Whether the optional passes run.
    pub fn are_enabled(self) -> bool {
        self == Self::Enabled
    }
}

/// Whether a program without a top-level `main` is an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPoint {
    /// A binary: a missing `main` surfaces as a diagnostic, not a link failure.
    Required,
    /// A fragment or an in-progress edit, which naturally lacks `main`.
    Optional,
}

impl EntryPoint {
    /// Whether a missing `main` is reported.
    pub fn is_required(self) -> bool {
        self == Self::Required
    }
}
