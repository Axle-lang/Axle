//! Payload structs and small enums carried by `HirStmtKind` variants, one file per
//! statement family. Adding a statement shape touches its family file for the data and
//! `stmt/mod.rs` for the discriminant.
//!
//! Exit invariant: every payload is re-exported here, so `stmt::payloads::X` and
//! `stmt::X` stay the addresses callers use.

mod arrays;
mod control;
mod loops;

pub use arrays::*;
pub use control::*;
pub use loops::*;
