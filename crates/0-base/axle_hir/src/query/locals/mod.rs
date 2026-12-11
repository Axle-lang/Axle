//! Which locals a subtree binds, names, reads or writes, and which of them
//! are a reassignable copy of a parameter.

pub mod binders;
pub mod local_collect;
pub mod local_mentions;
pub mod param_copies;
