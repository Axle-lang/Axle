//! Whether the value a launch resolves to is its consumer's to release.
//!
//! A launch — `spawn f(args)`, a call to a machine, `Future::all` — hands
//! the value its target returned to whoever consumes the handle. That value is
//! the consumer's to release only under the proof a direct `let x = f(args)` is
//! released under:
//!
//! - an owned object, a `T[]`, a struct — the callee leaves its caller the sole
//!   owner (`returns_fresh`'s verdict, or the `returned_storage` stamp it
//!   leaves behind);
//! - a `string` — the callee hands back a fresh buffer (`OwnedStringProducers`);
//! - a `Shared<T>` — always: a `Shared`-returning call hands its caller one
//!   strong count, and the launching thunk is that caller.
//!
//! A bodiless function declared to return a `Future<string>` or a
//! `Future<Handle>` is trusted the way a bodiless `string` shim is: the runtime
//! minted the value for this call. A target whose body never hands a value
//! back — it throws or never ends — has nothing to alias, whatever it declares.
//!
//! The producer side — a worker releasing a thread's discarded value, the
//! runtime releasing a task value nobody claimed, a join's collector releasing
//! a child it will not hand on — holds the launch and asks [`ResultProofs`]
//! (`proofs`). The consumer side holds a handle, and a handle says nothing
//! about the launch behind it: [`AwaitedValues`] (`awaited`) follows one within
//! a function, through locals every write of which is a proven launch, and
//! answers no for a handle that came from anywhere else, such as a parameter. Three
//! doors carry the proof from one function to another: a call returning a task,
//! judged by the callee's own verdict; a call returning an array of them
//! (`launchers`); and a field every store into which is a proven launch
//! (`FutureFieldLaunches`).
//!
//! # Which way it errs
//!
//! Every "no" is a value nobody releases: a leak. A "yes" on an alias
//! (`fn child(h : Holder) : Node { return h.n; }`) is the consumer and the
//! real owner both destroying one object, so the proof is required on both
//! sides and never assumed from the type.

mod awaited;
mod future_fields;
mod handle_sources;
mod launchers;
mod proofs;
mod release;
#[cfg(test)]
mod tests;

pub(crate) use awaited::AwaitedValues;
pub(crate) use proofs::{
    result_may_borrow_arguments, CalleeVerdicts, ResultFacts, ResultOwner, ResultProofs,
};
pub(crate) use release::{release_of, release_of_result, DeclaredShapes, ReleaseShapes};
