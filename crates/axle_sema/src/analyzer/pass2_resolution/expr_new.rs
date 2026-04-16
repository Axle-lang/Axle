//! `new ClassName(args)` resolution.
//!
//! Type-checks each constructor argument, validates the arity against
//! the sema-synthesised constructor (`ClassName_new`), and returns
//! `Pointer<Named { class_name }>` — the runtime representation of a
//! heap-allocated class instance. Also records a
//! [`ResolvedCallTarget::Constructor`] entry in the CallGraph so codegen
//! can trust a single lookup for every `new`-expression.

use crate::ir::ResolvedCallTarget;
use crate::{SemanticError, SemanticResult, SymbolKind};
use axle_ast::{AxleType, Expression, Span};
use axle_common::NodeId;

impl crate::Analyzer {
    /// Resolve the type of a `new ClassName(args)` expression.
    ///
    /// `new_span` is the source location of the overall `new` expression
    /// — used to anchor the arity diagnostic on the call site rather
    /// than on a (possibly missing) first argument.
    pub(crate) fn infer_new_expr(
        &mut self,
        call_id: NodeId,
        class_name: &str,
        args: &mut [Expression],
        new_span: Span,
    ) -> SemanticResult<AxleType> {
        // Walk every argument so the sub-expressions carry resolved_type.
        let arg_types: Vec<AxleType> = args
            .iter_mut()
            .map(|a| self.infer_expr_type(a))
            .collect::<SemanticResult<_>>()?;

        // Arity + per-arg type check against the synthesised ctor
        // (`ClassName_new(self, ...user_params)`).
        let ctor_name = format!(
            "{}{}",
            class_name,
            crate::analyzer::synthesize_class_members::CONSTRUCTOR_SUFFIX
        );
        if let Some(sym) = self.symbol_table.lookup(&ctor_name) {
            if let SymbolKind::Function { params, .. } = sym.kind {
                // First param is the synthetic `self`; the caller
                // supplies params.len() - 1 user-visible arguments.
                let expected = params.len().saturating_sub(1);
                if args.len() != expected {
                    self.errors.push(SemanticError::wrong_argument_count(
                        expected,
                        args.len(),
                        new_span,
                    ));
                } else {
                    // params[0] is `self`; user params start at index 1.
                    for (i, arg_ty) in arg_types.iter().enumerate() {
                        let expected_ty = &params[i + 1];
                        if !self.is_type_compatible(expected_ty, arg_ty) {
                            self.errors.push(SemanticError::type_mismatch(
                                format!(
                                    "Constructor argument {} type mismatch: expected {}, found {}",
                                    i, expected_ty, arg_ty
                                ),
                                args[i].span,
                            ));
                        }
                    }
                }
            }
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
