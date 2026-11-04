//! Fallibility of a `#[axle_native]` shim: the exception **classes** its body
//! can arm, derived from the native crate's call graph and crossed with the
//! `.axle` declaration it backs.
//!
//! A native is classified by its `.axle` `!` clause alone (`may_throw`), so a
//! shim that arms the exception slot while the declaration proves it clean is a
//! body codegen never polls. The slot is a thread-local with no frame owner: it
//! survives the return and the next unrelated poll fires it, attributing the
//! raise to a site that never made it. A shim that raises a **different class**
//! than the one it declares is the same defect one step finer: a `catch` on the
//! declared class does not take it, and the code after the call runs on a
//! failure it was written to handle.
//!
//! The scan asks one question of a body — which classes can it arm — and
//! answers it over the whole native crate, because a helper that raises
//! often sits beside the shim that calls it (`read_step` → `refusal::raise`)
//! and a file-local closure would miss exactly those edges. A class is read
//! where it is decided: a constant argument to `raise`, the constructor's fixed
//! class (`io_exception`, …), a `HandleRaise` factory at a `with_or_raise` call,
//! or a `from_bytes` whose bytes the type does not witness NUL-free.
//!
//! # The bound this guard draws
//!
//! Cross-crate calls are not followed: the compile-time graph of `axle_stdlib`
//! is the scan's universe. The runtime doors whose class is part of a shim's
//! contract are named in [`classes::RUNTIME_DOORS`] instead. Allocation failure
//! and an unwatchable reactor registration arm the same slot from inside the
//! runtime, but they are environmental conditions every allocation can meet
//! rather than classes a shim decides from its input, so no declaration could
//! usefully enumerate them; a door added there is one whose class a caller can
//! act on.
//!
//! A class the scan cannot name (a `raise` whose class argument is computed) is
//! reported, never accepted in silence: the crossing refuses a shim whose class
//! set is incomplete, because a declaration cannot be checked against a set the
//! build could not build.

mod body;
mod classes;
mod crossing;
mod graph;
mod source;

pub(crate) use classes::RaisedClasses;
pub(crate) use crossing::{crossing_issue, FallibleShim};
pub(crate) use graph::Fallibility;
pub(crate) use source::load_fallibility;
