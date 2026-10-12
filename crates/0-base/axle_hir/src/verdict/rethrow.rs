//! Whether a `try`'s dispatch chain can fall through every one of its clauses.
//!
//! Carried by [`crate::HirTryCatchStmt`]; written by `axle_sema`'s
//! `call_effects` pass from the classes that can reach the `try`, read by
//! codegen's dispatch chain to decide whether it keeps the "no clause matched"
//! tail.

/// What is proven about the exceptions that reach one `try`.
///
/// The dispatch chain tests the thrown class against each clause in turn, and
/// a class no clause names falls to a tail that runs the `finally` and passes
/// the failure outward. When every class that can arrive is named by some
/// clause, that tail is dead and the last test is a comparison whose answer is
/// known.
///
/// The default is the absence of a claim, because the mistake is asymmetric: a
/// `try` wrongly held `Never` sends a class no clause names into the last
/// handler, which then reads an object of another class as its own; a `try`
/// wrongly held `Possible` keeps a tail that never runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rethrow {
    /// Some class that can arrive is not covered by a clause (or nothing
    /// proves otherwise): the chain keeps its tail.
    #[default]
    Possible,
    /// Every class that can reach the `try` is covered by one of its clauses.
    Never,
}
