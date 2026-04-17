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
        // Walk each argument, capturing its inferred type so we can
        // cross-check against the method's declared parameter types.
        let arg_types: Vec<AxleType> = args
            .iter_mut()
            .map(|a| self.infer_expr_type(a))
            .collect::<SemanticResult<_>>()?;

        // Extract the class / struct name from the receiver type.
        let class_name = match &obj_type {
            AxleType::Named { name, .. } => name.clone(),
            AxleType::Pointer(inner) => match inner.as_ref() {
                AxleType::Named { name, .. } => name.clone(),
                _ => return Ok(AxleType::Inferred),
            },
            _ => return Ok(AxleType::Inferred),
        };

        // Look up the synthesised method by its mangled name, walking
        // up the inheritance chain if the method isn't defined directly
        // on `class_name`. Returns None → silently defer (method not
        // known to sema yet, parser/codegen may still handle it).
        let Some((mangled, sym)) = self.lookup_method_symbol(&class_name, method) else {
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
        } else if !is_variadic {
            // Arity matched: check each user argument against the
            // declared parameter type (skipping `params[0]`, which is
            // the synthetic `self`).
            for (i, arg_ty) in arg_types.iter().enumerate() {
                let expected_ty = &params[i + 1];
                if !self.is_type_compatible(expected_ty, arg_ty) {
                    self.errors.push(SemanticError::type_mismatch(
                        format!(
                            "Method argument {} type mismatch: expected {}, found {}",
                            i, expected_ty, arg_ty
                        ),
                        args[i].span,
                    ));
                }
            }
        }

        self.call_graph
            .insert(call_id, ResolvedCallTarget::Free { name: mangled });

        Ok(*return_type)
    }

    /// Walk the receiver's class inheritance chain looking for a
    /// synthesised method whose mangled name matches `BaseName_method`.
    ///
    /// Returns `Some((mangled_name, symbol))` for the first hit, or
    /// `None` when no class in the chain declares the method.
    fn lookup_method_symbol(
        &self,
        class_name: &str,
        method: &str,
    ) -> Option<(String, crate::Symbol)> {
        let mut current = Some(class_name.to_string());
        while let Some(name) = current {
            let mangled = format!("{}_{}", name, method);
            if let Some(sym) = self.symbol_table.lookup(&mangled) {
                return Some((mangled, sym));
            }
            // Not declared on this class — continue to its base, if any.
            current = match self.symbol_table.lookup(&name)?.kind {
                SymbolKind::Class { base, .. } => base,
                _ => None,
            };
        }
        None
    }
}
