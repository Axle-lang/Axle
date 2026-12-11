//! A callee resolved against a trait contract rather than a class table.
//!
//! [`trait_dispatch`] is the trait-typed receiver's method call, resolved
//! against the contract and the contracts it transitively extends;
//! [`trait_fallback`] is what a value receiver still finds when the class
//! table has no entry; and [`trait_box`] is the coercion that lets a
//! header-less value sit in a trait-typed slot at all.

pub(crate) mod trait_box;
pub(crate) mod trait_dispatch;
pub(crate) mod trait_fallback;
pub(crate) mod trait_qualified;

pub(crate) use trait_box::{synth_declared_boxes, try_box_coercion};
