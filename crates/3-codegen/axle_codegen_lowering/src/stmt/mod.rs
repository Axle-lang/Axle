//! Statement-level lowerings.
//!
//! `dispatcher.rs` holds the `match HirStmtKind` router; each
//! per-shape lowering (`if_stmt`, `return_stmt`, `var_decl`,
//! `break_continue`, …) lives in its own sibling file so the
//! dispatcher stays a pure router.

pub(crate) mod break_continue;
pub(crate) mod cleanup;
pub(crate) mod dispatcher;
pub(crate) mod drop_enum;
pub(crate) mod if_stmt;
pub(crate) mod return_stmt;
pub(crate) mod synchronized;
pub(crate) mod var_decl;

// The dispatcher and its siblings address crate-root helpers as `super::Name`;
// only names a child reaches are listed.
pub(crate) use super::expr::super_call;
pub(crate) use super::{
    dispatch_expr, exceptions, exit, free_stmt, loops, slot, HeapPtrSlot, ProgramCodegen,
};
