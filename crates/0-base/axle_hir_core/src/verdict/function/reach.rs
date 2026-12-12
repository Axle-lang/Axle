//! Whether a build can run a function at all.
//!
//! A program that depends on libraries carries far more bodies than it runs,
//! and every pass that walks the whole program pays for each of them. The
//! verdict is stamped once, after the checks that must see every body, and the
//! body of an unreached function is dropped with it: what follows analyses
//! and emits what the program can reach.

/// Whether execution starting at the program's entry can reach a function.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reach {
    /// The default, and the answer wherever no reachability was asked: a
    /// library, a check, an editor run. The body is analysed and emitted.
    #[default]
    Reached,
    /// No path from the entry point runs it. Its body has been dropped, and
    /// codegen emits a declaration for it, so a verdict that was wrong is an
    /// undefined symbol at the link and never a wrong program.
    Unreached,
}
