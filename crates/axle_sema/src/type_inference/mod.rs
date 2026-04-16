//! Legacy `type_inference/` — now thin re-exports into the thematic
//! modules under `analyzer/pass2_resolution/`. This module will be removed
//! entirely in Phase F of the rearchitecture plan.

pub mod binary_ops;
pub mod string_ops;

pub use crate::analyzer::pass2_resolution::expr_field_access::infer_field_type;
pub use binary_ops::check_binary_op;
pub use string_ops::check_add_op;
