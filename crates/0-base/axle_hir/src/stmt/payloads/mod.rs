//! Payload structs and small enums carried by `HirStmtKind` variants, one file per
//! statement family. Adding a statement shape touches its family file for the data and
//! `stmt/kind.rs` for the discriminant.
//!
//! Exit invariant: every payload is re-exported here, so a caller names a payload
//! through `stmt::payloads` or directly through `stmt`.

mod arrays;
mod control;
mod loops;
mod release;

pub use arrays::*;
pub use control::*;
pub use loops::*;
pub use release::*;
