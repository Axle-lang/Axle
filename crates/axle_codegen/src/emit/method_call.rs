//! Codegen for `obj.method(args)` — virtual-style dispatch by walking
//! the inheritance chain in `helpers::inheritance`.

use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::emit::error_messages;
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen MethodCall: call a method on a struct/class instance.
    pub fn codegen_method_call(
        &mut self,
        object: &Expression,
        method_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Codegen the object.
        let obj_value = self.codegen_expression(object)?;

        // Get the object's type.
        let obj_type = self.get_expr_type(object)?;

        // Extract struct/class name. Class instances are typed
        // `Pointer<Named { ClassName }>` in Axle's runtime representation
        // (reference semantics), so we accept both the direct Named form
        // and the Pointer wrapper.
        let struct_name = match &obj_type {
            axle_ast::AxleType::Named { name, .. } => name.clone(),
            axle_ast::AxleType::Pointer(inner) => match inner.as_ref() {
                axle_ast::AxleType::Named { name, .. } => name.clone(),
                _ => return Err(internal_err(error_messages::ERR_METHOD_ON_NON_STRUCT)),
            },
            _ => return Err(internal_err(error_messages::ERR_METHOD_ON_NON_STRUCT)),
        };

        // Walk the inheritance chain to resolve the method, matching
        // the sema-side lookup in
        // `infer_method_call_expr::lookup_method_symbol`.
        let func = self
            .resolve_inherited_method(&struct_name, method_name)
            .ok_or(CodegenError::Internal {
                message: format!("Unknown method: {}_{}", struct_name, method_name),
            })?;

        // Codegen arguments (with self as first argument).
        let mut arg_values = vec![obj_value];
        for arg in args {
            arg_values.push(self.codegen_expression(arg)?);
        }

        // Call the function.
        let arg_refs: Vec<_> = arg_values.iter().map(|v| (*v).into()).collect();
        let call_site = self
            .builder
            .build_call(func, &arg_refs, method_name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_METHOD))?;

        // Void methods (e.g. `fn reset() : void`) have no LLVM return
        // value; statement-position calls (`acc.reset();`) happily
        // discard the placeholder below, and codegen never reaches here
        // from a value-consuming context for a void method because sema
        // types the overall expression as Void.
        Ok(call_site
            .try_as_basic_value()
            .left()
            .unwrap_or_else(|| self.context.i32_type().const_zero().into()))
    }
}
