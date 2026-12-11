//! Expression-level lowerings.
//!
//! Houses the `HirExprKind` dispatcher plus every expression-shape lowering
//! without a dedicated sibling module. Specialised flavours live under
//! `aggregates/`, `assignment/`, `mem/`, `ops/`, `loops/`, `concurrency/`;
//! everything else, `match_expr` included, sits here.

pub(crate) mod args;
pub(crate) mod calls;
pub(crate) mod casts;
pub(crate) mod control;
pub(crate) mod dispatcher;
pub(crate) mod fn_value;
mod int_width;
pub(crate) mod layout_query;
pub(crate) mod leaves;
pub(crate) mod logic;
mod match_enum;
pub(crate) mod match_expr;
mod match_pattern;
mod narrow_convert;
mod narrow_guard;
pub(crate) mod numeric;
mod payload_lowerers;
pub(crate) mod range_value;
pub(crate) mod rtti;
pub(crate) mod strings;
pub(crate) mod stubs;
pub(crate) mod super_call;
pub(crate) mod trait_dispatch;

// The family's files address crate-root helpers as `super::Name`, so a child's
// `use` block names one module rather than two. Only names a child reaches
// are listed.
pub(crate) use super::{
    aggregates, allocation, assignment, builtins, concurrency, dispatch_stmt, exceptions, mem, ops,
    refcount, runtime_call, slot, ProgramCodegen,
};
// The `mod tests` blocks here reach the helper through this path.
#[cfg(test)]
pub(crate) use super::compile_hir_to_module;
