//! Function-level and parameter-level LLVM attribute derivers.
//!
//! These modules answer "which `nounwind` / `cold` / `noalias` /
//! `inlinehint` / runtime-helper attribute set does this function /
//! parameter deserve?" — never modify IR control flow.

pub mod call_conv;
pub mod fn_attrs;
pub mod inline_hint;
pub mod param_attrs;
pub mod pointee;
pub mod return_attrs;
pub mod runtime_attrs;
