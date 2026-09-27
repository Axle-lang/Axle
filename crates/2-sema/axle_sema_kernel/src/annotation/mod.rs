//! The annotation engine — whether an `@<name>(…)` written on a declaration
//! means something there, and what.
//!
//! A [`Registry`] holds one [`Spec`] per annotation: its name, the sites it
//! concerns, and the [`ValueShape`] of its value. [`resolve`] holds every
//! annotation written on one site to its spec in a single walk and answers
//! both halves at once — the values the site states ([`Resolved`]) and the
//! annotations it did not take ([`Refusal`]). A checker reports the refusals,
//! a reader takes the values, and because both come from the same walk no
//! reader can honour an annotation the checker refused, or miss one it took.
//!
//! Language-agnostic: the site type `S` and the position type `P` are the
//! caller's, the caller lowers its own syntax into [`Written`], and it words
//! each refusal itself. The engine knows shapes, never an annotation.

mod refusal;
mod registry;
mod resolve;
mod spec;
mod written;

pub use refusal::Refusal;
pub use registry::{AlreadyRegistered, Registry, Suggestion};
pub use resolve::{resolve, Resolution, Resolved, Value};
pub use spec::{Repeat, Spec, ValueShape};
pub use written::{Literal, Written, WrittenArg};
