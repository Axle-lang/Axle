//! Member-access / pointer-deref / lvalue lowerings, grouped per
//! the S-05 audit. The directory is named `access_grp/` rather
//! than `access/` to avoid clashing with the `access` module
//! name that callers across the crate already import.

pub mod access;
pub mod lvalue;
pub mod pointer_ops;
