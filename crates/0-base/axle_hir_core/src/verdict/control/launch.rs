//! What a launch is settled to do: which runtime it reaches, and what becomes of
//! the value the launched call returns.
//!
//! Both ride on the launch node, so a reader is an exhaustive `match`.

use crate::naming;
use crate::verdict::{HandedRelease, SlotDropKind, ValueRelease};

/// Which runtime a launch reaches. Total, so a codegen reader is an
/// exhaustive `match` and a third runtime breaks compilation until it is
/// handled (CONV-003).
///
/// It rides **on the node** (a field of [`HirSpawn`]), never in an
/// `HirNodeId`-keyed side table: `inline_trivial` and generic instantiation
/// renumber what they copy, and a lost entry would read as "this launch is a
/// task" on a launch that should have been an OS thread — a silent loss of
/// parallelism, which compiles and runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpawnRuntime {
    /// `spawn f(args)` whose body needs a stack: a task on a pooled one
    /// (`axle_task_spawn`).
    #[default]
    Task,
    /// `Thread::run(f, args…)` — an OS thread the runtime creates
    /// (`axle_thread_spawn`).
    OsThread,
    /// `Thread::create(f, args…)` — an OS thread the runtime prepares and does
    /// not start (`axle_thread_create`); the handle's `run()` starts it.
    OsThreadCreated,
    /// `spawn f(args)` whose body is a state machine that never waits from
    /// inside a resume: a frame on the pool and no stack (`axle_coro_launch`).
    /// A program tells it from [`SpawnRuntime::Task`] by its memory alone.
    Coroutine,
}

impl SpawnRuntime {
    /// Whether the launch is a `spawn`, which the pool runs and whose `Future`
    /// an `await` consumes, whatever its body runs on.
    pub fn is_pooled(self) -> bool {
        match self {
            SpawnRuntime::Task | SpawnRuntime::Coroutine => true,
            SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => false,
        }
    }

    /// The verb the source writes for this backing, for a diagnostic or a HIR
    /// dump: the backings share one node and one handle type, so the spelling
    /// is all that tells a reader which door the program went through.
    ///
    /// Every arm is composed from [`axle_hir_core::naming`], one home per spelling, so
    /// a surface rename cannot leave the diagnostic behind.
    pub fn verb(self) -> String {
        match self {
            SpawnRuntime::Task | SpawnRuntime::Coroutine => naming::SPAWN_KEYWORD.to_string(),
            SpawnRuntime::OsThread => {
                naming::qualified_method_key(naming::THREAD_TYPE_NAME, naming::THREAD_RUN_METHOD)
            }
            SpawnRuntime::OsThreadCreated => {
                naming::qualified_method_key(naming::THREAD_TYPE_NAME, naming::THREAD_CREATE_METHOD)
            }
        }
    }
}

/// Who releases an argument a coroutine only borrows, once the coroutine is
/// over.
///
/// An `own` parameter is the frame's at every creation. A borrowed one depends
/// on where the coroutine is created, so the fact rides on the creation and not
/// on the callee: the caller withholds its release, the frame files one, and
/// the two read this one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LentArguments {
    /// The frame, which the caller may not outlive: the future is stored,
    /// returned or passed on.
    #[default]
    FrameTakesOver,
    /// The caller, as for any call that borrows: an `await` consumes the future
    /// where it is made, or a launch states the fate of each argument itself
    /// (`ArgHandover`).
    CallerKeeps,
}

/// What becomes of the value a launched call returns.
///
/// A `Future<T>` hands its `T` to the `await` that consumes it, so the worker
/// widens the value into the handle's `i64` slot. A `Thread` hands nothing on —
/// `join()` yields `void` — so a value widened there would be a value no one
/// ever narrows, and an owned one would leak. The fate is stated here rather
/// than read off [`SpawnRuntime`] by codegen, because what a discarded value
/// needs released is a reading of its type only sema may make (CONV-001).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SpawnResult {
    /// Widened into the handle's slot for the consumer to narrow. The only fate
    /// that crosses the slot, so the only one E0729's portability gate reads.
    Handed {
        /// How the runtime releases the value when nobody consumes it: a handle
        /// a `.timeout` gave up on, whose task settles later. `None` leaves it
        /// alone, under the same rule as [`Self::Discarded`].
        unclaimed: Option<ValueRelease>,
    },
    /// Never consumed: the worker releases it in place, when the entry is proven
    /// to hand its caller ownership of the value. `None` is a value the worker
    /// must leave alone: a scalar, a shape nothing releases, or a value the
    /// entry may have been handed rather than made (`return p;`), which its
    /// launching frame still releases. Each leaks rather than releases twice or
    /// through the wrong primitive.
    Discarded(Option<DiscardedRelease>),
}

impl SpawnResult {
    /// The release the runtime owes a handed value nobody consumes; `None` for a
    /// discarded one, which never reaches a handle.
    pub fn unclaimed(&self) -> Option<&ValueRelease> {
        match self {
            SpawnResult::Handed { unclaimed } => unclaimed.as_ref(),
            SpawnResult::Discarded(_) => None,
        }
    }
}

/// How the worker releases a value nobody will consume. One of the two, so a
/// value released both ways cannot be written down.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiscardedRelease {
    /// Through the runtime primitive [`SlotDropKind::of_value`] names.
    Slot(SlotDropKind),
    /// Through the release a transferred argument of that shape gets, for what
    /// no primitive names: a `T[]`, a struct with a destructor, a stdlib handle,
    /// or an object the entry took through `own` and handed back.
    Walked(HandedRelease),
}

impl From<ValueRelease> for DiscardedRelease {
    fn from(release: ValueRelease) -> Self {
        match release {
            ValueRelease::Slot(kind) => Self::Slot(kind),
            ValueRelease::Array(owed) => Self::Walked(HandedRelease::Array(owed.element_cleanup)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unclaimed_answers_the_release_of_a_handed_value() {
        let string = ValueRelease::Slot(SlotDropKind::String);
        for unclaimed in [None, Some(string)] {
            let handed = SpawnResult::Handed {
                unclaimed: unclaimed.clone(),
            };
            assert_eq!(handed.unclaimed(), unclaimed.as_ref());
        }
    }

    #[test]
    fn test_unclaimed_of_a_discarded_value_is_none() {
        let released = DiscardedRelease::Slot(SlotDropKind::String);
        assert_eq!(SpawnResult::Discarded(Some(released)).unclaimed(), None);
        assert_eq!(SpawnResult::Discarded(None).unclaimed(), None);
    }
}
