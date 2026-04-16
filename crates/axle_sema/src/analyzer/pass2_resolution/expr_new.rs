//! `new ClassName(args)` resolution.
//!
//! Type-checks each constructor argument (for side-effect errors) and
//! returns `Pointer<Named { class_name }>` — the runtime representation
//! of a heap-allocated class instance. Also records a
//! [`ResolvedCallTarget::Constructor`] entry in the CallGraph so codegen
//! can trust a single lookup for every `new`-expression.

use crate::SemanticResult;
use crate::ir::ResolvedCallTarget;
use axle_ast::{AxleType, Expression};
use axle_common::NodeId;

impl crate::Analyzer {
    /// Resolve the type of a `new ClassName(args)` expression.
    pub(crate) fn infer_new_expr(
        &mut self,
        call_id: NodeId,
        class_name: &str,
        args: &mut [Expression],
    ) -> SemanticResult<AxleType> {
        for arg in args {
            self.infer_expr_type(arg).map(|_| ())?;
        }
        self.call_graph.insert(
            call_id,
            ResolvedCallTarget::Constructor {
                class_name: class_name.to_string(),
            },
        );
        Ok(AxleType::Pointer(Box::new(AxleType::Named {
            name: class_name.to_string(),
            generic_args: vec![],
        })))
    }
}
