//! Function call resolution: `callee(args)`.
//!
//! Splits in two parts:
//!   - [`infer_function_call_expr`] — the top-level dispatch that routes
//!     to the named-call fast-path for `Identifier` callees and walks the
//!     args + callee for complex callees (method call, closure call).
//!   - [`infer_named_call_expr`] — resolves an identifier-callee against
//!     the symbol table (Function / Class constructor / Import) and
//!     validates arity + argument types.
//!
//! Both paths feed the [`CallGraph`](crate::ir::CallGraph) with a
//! `ResolvedCallTarget` keyed by the call expression's `NodeId` — the
//! Phase D contract for codegen consumption.

use crate::ir::ResolvedCallTarget;
use crate::{SemanticError, SemanticResult, SymbolKind};
use axle_ast::{AxleType, Expression, ExpressionKind, Span};
use axle_common::NodeId;

impl crate::Analyzer {
    /// Resolve the type of a `callee(args)` expression.
    pub(crate) fn infer_function_call_expr(
        &mut self,
        call_id: NodeId,
        callee: &mut Expression,
        args: &mut [Expression],
        call_span: Span,
    ) -> SemanticResult<AxleType> {
        if let ExpressionKind::Identifier(func_name) = &callee.kind {
            let func_name = func_name.clone();
            let callee_span = callee.span;
            if let Some(sym) = self.symbol_table.lookup(&func_name) {
                callee.resolved_type = Some(sym.symbol_type);
            }
            return self.infer_named_call_expr(call_id, &func_name, args, callee_span, call_span);
        }

        // Complex callee (method call, closure call, ...): type-check args
        // and the callee for side-effect errors; the actual callable-type
        // resolution is deferred to phase 05 method resolution.
        let _ = self.infer_expr_type(callee)?;
        for arg in args {
            self.infer_expr_type(arg).map(|_| ())?;
        }
        Ok(AxleType::Inferred)
    }

    /// Resolve a call whose callee is a bare identifier (`foo(args)`).
    pub(crate) fn infer_named_call_expr(
        &mut self,
        call_id: NodeId,
        func_name: &str,
        args: &mut [Expression],
        callee_span: Span,
        call_span: Span,
    ) -> SemanticResult<AxleType> {
        if let Some(symbol) = self.symbol_table.lookup(func_name) {
            match symbol.kind {
                SymbolKind::Function {
                    return_type,
                    params,
                    is_variadic,
                    ..
                } => {
                    if !is_variadic && args.len() != params.len() {
                        self.errors.push(SemanticError::wrong_argument_count(
                            params.len(),
                            args.len(),
                            call_span,
                        ));
                    }
                    for (i, arg) in args.iter_mut().enumerate() {
                        let arg_span = arg.span;
                        let arg_type = self.infer_expr_type(arg)?;
                        if i < params.len() && !self.is_type_compatible(&params[i], &arg_type) {
                            self.errors.push(SemanticError::type_mismatch(
                                format!(
                                    "Argument {} type mismatch: expected {}, found {}",
                                    i, params[i], arg_type
                                ),
                                arg_span,
                            ));
                        }
                    }
                    self.call_graph.insert(
                        call_id,
                        ResolvedCallTarget::Free {
                            name: func_name.to_string(),
                        },
                    );
                    // Generic return type: let the caller widen to any concrete type.
                    let resolved_return = if self.is_unresolved_named(&return_type) {
                        AxleType::Inferred
                    } else {
                        *return_type
                    };
                    Ok(resolved_return)
                }
                SymbolKind::Class { .. } => {
                    // Constructor call without `new`: DivisionByZeroException(args)
                    for arg in args {
                        if let Err(e) = self.infer_expr_type(arg) {
                            self.errors.extend(e);
                        }
                    }
                    self.call_graph.insert(
                        call_id,
                        ResolvedCallTarget::Constructor {
                            class_name: func_name.to_string(),
                        },
                    );
                    Ok(AxleType::Named {
                        name: func_name.to_string(),
                        generic_args: vec![],
                    })
                }
                SymbolKind::Import { .. } => {
                    // Imported symbol: callable with inferred return type
                    // (resolved at link time).
                    for arg in args {
                        self.infer_expr_type(arg).map(|_| ())?;
                    }
                    self.call_graph.insert(
                        call_id,
                        ResolvedCallTarget::Import {
                            name: func_name.to_string(),
                        },
                    );
                    Ok(AxleType::Inferred)
                }
                _ => Err(vec![SemanticError::new(
                    crate::error::ErrorCode::E0001,
                    format!("'{}' is not a function or import", func_name),
                    callee_span,
                )]),
            }
        } else if !self.in_throw_context() {
            Err(vec![SemanticError::undefined_variable(
                func_name,
                callee_span,
            )])
        } else {
            // In throw context: type-check args but tolerate undefined callee.
            for arg in args {
                if let Err(e) = self.infer_expr_type(arg) {
                    self.errors.extend(e);
                }
            }
            Ok(AxleType::Inferred)
        }
    }

    /// True when a `Named` type doesn't resolve in the current symbol table
    /// — typically an unmangled generic parameter in a function signature.
    fn is_unresolved_named(&self, ty: &AxleType) -> bool {
        if let AxleType::Named { name, .. } = ty {
            return self.symbol_table.lookup(name).is_none();
        }
        false
    }
}
