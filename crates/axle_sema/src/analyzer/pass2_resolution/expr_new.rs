//! `new ClassName(args)` resolution.
//!
//! Type-checks each constructor argument (for side-effect errors) and
//! returns `Pointer<Named { class_name }>` — the runtime representation
//! of a heap-allocated class instance. Constructor signature matching is
//! still deferred (handled during codegen via `pending_constructors`
//! until Phase F eliminates that path).

use crate::SemanticResult;
use axle_ast::{AxleType, Expression};

impl crate::Analyzer {
    /// Resolve the type of a `new ClassName(args)` expression.
    pub(crate) fn infer_new_expr(
        &mut self,
        class_name: &str,
        args: &mut [Expression],
    ) -> SemanticResult<AxleType> {
        for arg in args {
            self.infer_expr_type(arg).map(|_| ())?;
        }
        Ok(AxleType::Pointer(Box::new(AxleType::Named {
            name: class_name.to_string(),
            generic_args: vec![],
        })))
    }
}
