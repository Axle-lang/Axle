//! What a callee does with a parameter — read from its body, not its signature.
//!
//! A declaration says who may release a value. It does not say where the value
//! goes, and the two questions have different answers often enough that reading
//! the first as the second is a live double-free channel: a callee writing a
//! borrowed parameter into a field keeps it, declares nothing, and the caller's
//! teardown releases a buffer the object still points at.
//!
//! - [`store_away`] — does this callee park this parameter somewhere that
//!   outlives the call. Two stages: each body settles what it can alone, then
//!   the fact saturates along the argument positions bodies forward parameters
//!   into.
//! - [`keep`] — the rung that saturation carries: keeps nothing, keeps a hold
//!   without taking possession, or takes the value.
//! - [`capture`] — the one escape / capture walk over a parameter, read by the
//!   `Consumes` / `Borrows` refcount convention and by the `readonly` /
//!   `writeonly` / `nocapture` ABI-attribute stamp. One walk, so an attribute
//!   cannot claim what the convention denies.
//! - [`receiver`] — does this constructor keep a copy of the object it builds;
//!   the walk behind the receiver retention the escape analysis and the
//!   allocation lowering both read.

pub mod capture;
pub mod keep;
#[cfg(test)]
mod keep_lattice_tests;
pub mod receiver;
pub mod store_away;
#[cfg(test)]
mod twin_keep_tests;
#[cfg(test)]
mod wrapped_and_address_tests;
