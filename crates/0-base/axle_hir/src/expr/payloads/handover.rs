//! How a launch keeps its arguments alive: the per-argument handover vocabulary
//! the escape pass writes on a `Spawn` and `drop_insertion` and codegen read.

use crate::ids::{FunctionId, LocalId, TypeId};
use crate::stmt::ArrayElementCleanup;

/// How a launch keeps one of its arguments alive for the task's whole run.
///
/// A task outlives the frame that launched it, so an argument the frame
/// releases at its scope exit is a value the task may still be reading. Each
/// argument is co-owned by the task, handed to it, or left with the frame, and
/// which is a reading of ownership only sema may make (CONV-001).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ArgHandover {
    /// The worker does nothing with it: a scalar, a value the callee takes over
    /// through an `own` parameter, or one this frame does not own.
    #[default]
    Lent,
    /// A strong `Shared<T>` reference the task co-owns: the worker drops it once
    /// the target returns, the class naming the destructor of the last drop.
    CoOwned {
        class: Option<TypeId>,
        count: CountSource,
    },
    /// An owned value the launching frame gives up at the launch; the worker
    /// releases it once the target returns.
    Transferred(HandedRelease),
    /// The argument is a chain of field reads out of an owned object the
    /// launching frame obtained and names nowhere after the launch
    /// ([`crate::HirExpr::field_chain`]). The argument itself stays a borrow,
    /// but the object it points into is handed over whole: the launch packs
    /// the chain's root beside the arguments, and the worker releases it once
    /// the target returns — the object's destructor, which takes the field with
    /// it, then the free. The stamp names the root, so the launch reads it back
    /// without walking the argument.
    RootTransferred {
        /// The local the chain of field reads starts from.
        root: LocalId,
        /// The release the worker owes the root.
        release: HandedRelease,
    },
    /// A stdlib handle the launching frame stops closing: a registry index any
    /// number of tasks may name, with no count to say when the last one is done.
    /// Left open rather than closed under a task still using it.
    Abandoned,
}

impl ArgHandover {
    /// `true` when the launching frame no longer releases the argument: the
    /// task releases it, or nothing does.
    ///
    /// A [`Self::RootTransferred`] argument is not one: the value passed is a
    /// borrow, and what the task releases is the object it was read out of.
    pub fn frame_gives_up(&self) -> bool {
        match self {
            ArgHandover::Transferred(_) | ArgHandover::Abandoned => true,
            ArgHandover::RootTransferred { .. }
            | ArgHandover::Lent
            | ArgHandover::CoOwned { .. } => false,
        }
    }

    /// `true` when the task only borrows the argument: nothing is raised,
    /// handed over or left open for it, and the launching frame stays the sole
    /// owner of what it passed.
    pub fn is_lent(&self) -> bool {
        match self {
            ArgHandover::Lent => true,
            ArgHandover::CoOwned { .. }
            | ArgHandover::Transferred(_)
            | ArgHandover::RootTransferred { .. }
            | ArgHandover::Abandoned => false,
        }
    }
}

/// Where the task's reference to a co-owned `Shared<T>` argument comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CountSource {
    /// The frame keeps its own reference, so the launch raises the count once
    /// for the task when it packs the argument.
    Raised,
    /// The argument is a fresh reference nothing else holds (an allocation, a
    /// call result): the task takes that count over and raises none.
    Handed,
}

/// The release a transferred argument is owed once the target returns — the
/// same release the launching frame would have run at its scope exit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HandedRelease {
    /// An owned `string`: `axle_string_free`.
    String,
    /// A single heap object: its class destructor, then `libc::free`. The class
    /// is the object's, whether or not it has a destructor.
    Object(Option<TypeId>),
    /// A dynamic `T[]`: the element walk this cleanup names, then the buffer.
    Array(ArrayElementCleanup),
    /// A struct value whose type owns heap fields: its destructor over the
    /// worker's copy, which the frame reclaims.
    Struct(TypeId),
    /// A stdlib handle-class instance — an `i64` registry index, not storage,
    /// so `free` would be handed a number. The release is the class's native
    /// `__release` ([`crate::naming::HANDLE_RELEASE_METHOD`]), the same call
    /// `drop_insertion` stamps at a handle local's scope exit. Carries the
    /// resolved [`FunctionId`] — read off
    /// [`crate::HirProgram::stdlib_handle_teardowns`] by the pass that stamps
    /// it — so codegen needs no second lookup.
    Handle(FunctionId),
    /// A `dyn Trait` value: the concrete class, hence its destructor, is known
    /// only from the object's type tag, so the worker runs the trait's tag
    /// dispatch (destructor, then free) exactly as the frame's scope exit
    /// would.
    Trait(TypeId),
}

/// The handover an argument has when no analysis wrote one.
pub(super) static LENT: ArgHandover = ArgHandover::Lent;
