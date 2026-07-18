//! Core sema tests — happy paths and localized error paths.
//!
//! Split thematically so each file focuses on one concern:
//!
//! * [`types`]        — type inference, checking, coercion, pointers
//! * [`operators`]    — binary / arithmetic / logical / string-concat
//!                      / complex-expression operator coverage
//! * [`scope`]        — scope, shadowing, mutability, globals,
//!                      variable resolution
//! * [`control_flow`] — function calls, returns, control flow,
//!                      variadic, arrays
//! * [`declarations`] — top-level + nested declarations + nested
//!                      functions
//! * [`error_cases`]  — additional error coverage + error message
//!                      quality
//! * [`imports`]      — import directive resolution + alias semantics

mod control_flow;
mod declarations;
mod error_cases;
mod imports;
mod operators;
mod scope;
mod simd;
mod types;
