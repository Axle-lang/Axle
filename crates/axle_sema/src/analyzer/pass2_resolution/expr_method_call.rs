//! Method call resolution: `object.method(args)`.
//!
//! Class methods are synthesised as top-level `FunctionDecl`s named
//! `ClassName_method` during Pass 1 (see
//! `analyzer::synthesize_class_members`). Method dispatch therefore
//! boils down to a symbol-table lookup of that mangled name plus the
//! usual arity / argument-type checks.
//!
//! When the receiver's type resolves to a class we know, we also
//! record the call in [`CallGraph`](crate::ir::CallGraph) under the
//! `Free { name: "ClassName_method" }` variant — codegen already
//! resolves all call targets by name, so no new variant is needed.

use crate::ir::ResolvedCallTarget;
use crate::{SemanticError, SemanticResult, SymbolKind};
use axle_ast::{AxleType, Expression, Span};
use axle_common::NodeId;

impl crate::Analyzer {
    /// Resolve the type of `object.method(args)`.
    ///
    /// Falls through to `AxleType::Inferred` when the receiver's type
    /// isn't a known class (interface dispatch, generics, …); callers
    /// get a meaningful type for the common case while deferring the
    /// tricky ones to later phases.
    pub(crate) fn infer_method_call_expr(
        &mut self,
        call_id: NodeId,
        object: &mut Expression,
        method: &str,
        args: &mut [Expression],
        call_span: Span,
    ) -> SemanticResult<AxleType> {
        let obj_type = self.infer_expr_type(object)?;
        for arg in args.iter_mut() {
            self.infer_expr_type(arg).map(|_| ())?;
        }

        // Extract the class / struct name from the receiver type.
        let class_name = match &obj_type {
            AxleType::Named { name, .. } => name.clone(),
            AxleType::Pointer(inner) => match inner.as_ref() {
                AxleType::Named { name, .. } => name.clone(),
                _ => return Ok(AxleType::Inferred),
            },
            _ => return Ok(AxleType::Inferred),
        };

        // Look up the synthesised method by its mangled name.
        let mangled = format!("{}_{}", class_name, method);
        let Some(sym) = self.symbol_table.lookup(&mangled) else {
            // Method isn't registered — likely parser-supported but
            // sema doesn't know about it yet. Defer to Inferred rather
            // than hard-erroring.
            return Ok(AxleType::Inferred);
        };

        let SymbolKind::Function {
            return_type,
            params,
            is_variadic,
            ..
        } = sym.kind
        else {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                format!(
                    "'{}' resolved to a non-function symbol when called as a method",
                    mangled
                ),
                call_span,
            )]);
        };

        // Arity check. Remember the first param is the synthetic `self`,
        // so the caller passes `params.len() - 1` arguments.
        let expected_user_args = params.len().saturating_sub(1);
        if !is_variadic && args.len() != expected_user_args {
            self.errors.push(SemanticError::wrong_argument_count(
                expected_user_args,
                args.len(),
                call_span,
            ));
        }

        self.call_graph
            .insert(call_id, ResolvedCallTarget::Free { name: mangled });

        Ok(*return_type)
    }
}
