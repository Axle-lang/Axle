//! Codegen for `super(args)` — parent-class constructor call.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};

impl<'ctx> Codegen<'ctx> {
    /// Codegen super call: calls parent class constructor with arguments.
    pub(crate) fn codegen_super_call(
        &mut self,
        args: &[axle_ast::Expression],
        _span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        // Look up `self` in scope (should exist in constructors).
        let self_ptr = self
            .scope
            .lookup(labels::SELF)
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_SUPER_NO_SELF.to_string(),
            })?;

        // Get the type of self from current function name.
        // Constructors are named ClassName_new, so extract ClassName.
        let current_fn = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_SUPER_OUTSIDE_FUNCTION.to_string(),
        })?;

        let fn_name = current_fn.get_name().to_string_lossy().to_string();

        // Extract class name from ClassName_new.
        let class_name = if fn_name.ends_with(labels::CONSTRUCTOR_SUFFIX) {
            fn_name[..fn_name.len() - labels::CONSTRUCTOR_SUFFIX.len()].to_string()
        } else {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_SUPER_OUTSIDE_CONSTRUCTOR.to_string(),
            });
        };

        // Look up parent class from TypeMapper.
        let parent_class_name =
            self.type_mapper
                .get_class_parent(&class_name)
                .ok_or(CodegenError::Internal {
                    message: format!(
                        "super() call in class {} which has no parent class",
                        class_name
                    ),
                })?;

        // Look up parent constructor.
        let parent_constructor_name =
            format!("{}{}", parent_class_name, labels::CONSTRUCTOR_SUFFIX);
        let parent_constructor = self
            .functions
            .get(&parent_constructor_name)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!(
                    "Parent class {} has no constructor {}",
                    parent_class_name, parent_constructor_name
                ),
            })?;

        // Build argument list: self + all args.
        let mut arg_values = vec![self_ptr.into()];
        for arg in args {
            arg_values.push(self.codegen_expression(arg)?);
        }

        let arg_refs: Vec<_> = arg_values.iter().map(|v| (*v).into()).collect();

        self.builder
            .build_call(parent_constructor, &arg_refs, &parent_constructor_name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_PARENT_CONSTRUCTOR))?;

        Ok(())
    }
}
