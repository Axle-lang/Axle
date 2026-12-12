//! Folding code a module did not define into it: one module into another,
//! bitcode blobs by need, and named IR leaves.
//!
//! Entry: a destination [`Module`](super::Module) the caller owns. Exit: the
//! same module, holding the bodies it asked for and nothing it did not.

pub(crate) mod link;
pub(crate) mod link_needed;
pub(crate) mod native_ir;
