//! Why a run of statements cannot leave its function, in the program's own
//! terms.
//!
//! Entry: the first construct [`super::scan::Scan`] meets that a second
//! function could not stand for. Exit: one variant per kind of construct, each
//! with the sentence a journal line carries, so a reader asking why a loop or a
//! branch stayed is told which construct to remove and not that "the scan
//! refused".

/// The first construct of a run that keeps it in its function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes) enum RunRefusal {
    /// A `return` or a `throw`: the run would leave its caller, not itself.
    LeavesTheFunction,
    /// A `try`, a `synchronized` block or a `defer`: bound to the frame that
    /// runs the cleanup.
    BoundToTheFrame,
    /// A `super` call: it names the enclosing method's base.
    SuperCall,
    /// A nested item declaration: it belongs to the enclosing body.
    NestedItem,
    /// A node a failed check left behind.
    Malformed,
    /// A store into a parameter that is not an array element: the new function
    /// would write its own copy.
    WritesAParameter,
    /// The address of a local or a parameter is taken: the new function would
    /// receive a copy at another address.
    TakesTheAddressOfABinding,
    /// A call that may throw, or whose callee cannot be resolved.
    CallMayThrow,
    /// A constructor call: it emits a call whose frame the run would take.
    ConstructorCall,
    /// An arena allocation: the frame of the arena is one body's.
    ArenaFrame,
    /// A `match`: it binds names through a pattern the new function lacks.
    BindsThroughAPattern,
    /// A `spawn`, an `await`, an async block or a coroutine: it suspends.
    Suspends,
    /// A lambda or a closure: it shares the enclosing environment.
    CapturesAnEnvironment,
}

impl RunRefusal {
    /// The construct, as a journal line names it.
    pub(in crate::hir_passes) fn describe(self) -> &'static str {
        match self {
            RunRefusal::LeavesTheFunction => {
                "a `return` or `throw` leaves the function from inside it"
            }
            RunRefusal::BoundToTheFrame => {
                "a `try`, `synchronized` or `defer` is bound to its function's frame"
            }
            RunRefusal::SuperCall => "a `super` call names the enclosing method's base",
            RunRefusal::NestedItem => "a nested declaration belongs to the enclosing body",
            RunRefusal::Malformed => "a node an earlier check refused is still in the body",
            RunRefusal::WritesAParameter => {
                "it writes a parameter other than through an array element"
            }
            RunRefusal::TakesTheAddressOfABinding => {
                "it takes the address of a local or a parameter"
            }
            RunRefusal::CallMayThrow => {
                "it calls something that may throw, or that cannot be resolved"
            }
            RunRefusal::ConstructorCall => "it calls a constructor, whose frame the run would take",
            RunRefusal::ArenaFrame => "it allocates in the arena, whose frame is one body's",
            RunRefusal::BindsThroughAPattern => "a `match` binds names through a pattern",
            RunRefusal::Suspends => "it spawns, awaits or builds a coroutine",
            RunRefusal::CapturesAnEnvironment => {
                "a lambda or closure shares the enclosing environment"
            }
        }
    }
}
