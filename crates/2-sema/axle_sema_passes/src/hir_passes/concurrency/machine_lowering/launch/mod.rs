//! The sites that start a machine: a call becomes the creation of its frame
//! ([`call_sites`]), and a `spawn` learns whether it can run without a stack
//! ([`backing`]).

pub(super) mod backing;
pub(super) mod call_sites;
