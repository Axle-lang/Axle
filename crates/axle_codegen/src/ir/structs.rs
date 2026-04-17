use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::expression::FieldInit;
use axle_ast::{ClassDecl, ClassMember, Expression, StructDecl};
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

/// Mangle an Axle type name into a module-qualified LLVM type name.
///
/// `struct Point` declared in module `axle_main` becomes the LLVM type
/// `axle_main::Point`. Two modules defining the same `struct Point`
/// therefore produce distinct LLVM types, fixing the cross-module
/// collision described in BUG-C6 of the audit.
///
/// When the module name is empty (shouldn't happen in practice, but
/// cheap to guard) we return the bare name so behaviour matches the
/// pre-T7 codepath.
pub(crate) fn mangle_type_name(module_name: &str, type_name: &str) -> String {
    if module_name.is_empty() {
        type_name.to_string()
    } else {
        format!("{}::{}", module_name, type_name)
    }
}

impl<'ctx> Codegen<'ctx> {
    /// Declare a struct type: create LLVM struct type and register it.
    pub fn declare_struct_type(&mut self, s: &StructDecl) -> Result<(), CodegenError> {
        // Map field types to LLVM types
        let field_types: Result<Vec<_>, _> = s
            .fields
            .iter()
            .map(|f| self.type_mapper.map_type(&f.field_type))
            .collect();
        let field_types = field_types?;

        // LLVM type name is mangled with the module name to avoid
        // cross-module collisions (BUG-C6 of the audit). The TypeMapper
        // still keys on the bare Axle name, so lookups and callers
        // remain source-level.
        let mangled = mangle_type_name(self.module.get_name().to_str().unwrap_or(""), &s.name);
        let struct_type = self.context.opaque_struct_type(&mangled);
        struct_type.set_body(&field_types, false); // false = not packed

        // Register in type mapper under the Axle-visible name.
        self.type_mapper
            .register_struct(s.name.clone(), struct_type);

        // Register field metadata (for field lookup)
        let field_metadata: Vec<(String, axle_ast::AxleType)> = s
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.field_type.clone()))
            .collect();
        self.type_mapper
            .register_struct_fields(s.name.clone(), field_metadata);

        Ok(())
    }

    /// Declare a class type: create LLVM struct with vtable pointer + fields.
    pub fn declare_class_type(&mut self, c: &ClassDecl) -> Result<(), CodegenError> {
        // First field: vtable pointer
        let ptr_type = self.context.ptr_type(Default::default());
        let mut field_types = vec![ptr_type.into()];

        // Collect remaining field types from ClassMember::Field and register field metadata
        let mut field_metadata: Vec<(String, axle_ast::AxleType)> = Vec::new();

        for member in &c.members {
            if let ClassMember::Field(field) = member {
                let llvm_type = self.type_mapper.map_type(&field.field_type)?;
                field_types.push(llvm_type);
                field_metadata.push((field.name.clone(), field.field_type.clone()));
            }
        }

        // Mangled LLVM name; TypeMapper still keys on the bare class name.
        let mangled = mangle_type_name(self.module.get_name().to_str().unwrap_or(""), &c.name);
        let struct_type = self.context.opaque_struct_type(&mangled);
        struct_type.set_body(&field_types, false);

        // Register in type mapper
        self.type_mapper
            .register_struct(c.name.clone(), struct_type);
        // Mark as class (has vtable pointer)
        self.type_mapper
            .mark_as_class(c.name.clone());

        // Register field metadata (fields start at index 1 because index 0 is vtable ptr)
        // Use register_class_fields to include vtable size in the total
        self.type_mapper
            .register_class_fields(c.name.clone(), field_metadata);

        // Register parent class if present
        if let Some(parent) = &c.base_class {
            self.type_mapper
                .register_class_parent(c.name.clone(), parent.to_string());
        }

        // Constructors are synthesised by sema as top-level FunctionDecls
        // (see axle_sema::analyzer::synthesize_class_members). They land
        // in `program.declarations` and are picked up by the regular
        // function-signature / function-body passes in `compile`, so
        // codegen no longer maintains a `pending_constructors` side-band
        // (BUG-C3 / BUG-C4).

        // TODO: Generate vtable for methods (Phase 8 after we have function pointers)

        Ok(())
    }

    /// Codegen StructInit: allocate struct and initialize fields.
    pub fn codegen_struct_init(
        &mut self,
        name: &str,
        fields: &[FieldInit],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Get the struct type
        let struct_type = self
            .type_mapper
            .get_struct(name)
            .ok_or(CodegenError::Internal {
                message: format!("Unknown struct type: '{}'", name),
            })?;

        // Allocate struct on the stack — entry-block helper so a literal
        // in a loop body doesn't grow the stack every iteration.
        let alloca =
            self.create_entry_block_alloca_llvm(struct_type.into(), labels::STRUCT_ALLOCA)?;

        // Initialize each field
        for (i, field_init) in fields.iter().enumerate() {
            let value = self.codegen_expression(&field_init.value)?;

            let gep = self
                .builder
                .build_struct_gep(struct_type, alloca, i as u32, &field_init.name)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to get field pointer: {}", field_init.name),
                })?;

            self.builder
                .build_store(gep, value)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_FIELD))?;
        }

        Ok(alloca.into())
    }

    /// Codegen FieldAccess: load a field from a struct/class.
    ///
    /// Preferred path: `access_id` is looked up in
    /// `self.field_resolution`, giving (owner, index, type) without any
    /// string lookups. Falls back to the legacy name-based
    /// `find_field_index` / `get_field_type` path for synthetic field
    /// accesses that sema never saw (e.g. constructor bodies until T10
    /// lands).
    pub fn codegen_field_access(
        &mut self,
        access_id: axle_common::NodeId,
        object: &Expression,
        field_name: &str,
        struct_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Try the sema-produced FieldResolution first.
        let resolved = self.field_resolution.get(access_id).cloned();

        let (owner_name, field_index, field_type, is_class) = match &resolved {
            Some(r) => {
                let is_class = self.type_mapper.is_class(&r.owner_name);
                // Sema's ResolvedField.field_index is the source-order
                // position (zero-based). Classes in LLVM carry a vtable
                // pointer at index 0, so shift every field index by 1
                // to match the struct layout `find_field_index` would
                // have returned.
                let llvm_index = if is_class { r.field_index + 1 } else { r.field_index };
                (r.owner_name.clone(), llvm_index, r.field_type.clone(), is_class)
            }
            None => {
                // Legacy fallback (synthetic expressions).
                let name = self.type_mapper.extract_named_type_name(struct_type)?;
                let is_class = self.type_mapper.is_class(&name);
                let idx = self.find_field_index(&name, field_name)?;
                let ty = self.get_field_type(&name, field_name)?;
                (name, idx, ty, is_class)
            }
        };

        // Codegen the object expression to get the struct pointer.
        // - Struct (value type): alloca IS the struct → use alloca directly.
        // - Class (reference type): alloca holds a heap pointer → load the pointer first.
        let obj_value = match &object.kind {
            axle_ast::ExpressionKind::Identifier(name) => {
                let alloca = self.scope.lookup_required(name, object.span)?;
                if is_class {
                    let ptr_type = self.context.ptr_type(inkwell::AddressSpace::default());
                    self.builder
                        .build_load(ptr_type, alloca, name)
                        .map_err(|_| crate::error::llvm_err("Failed to load class instance pointer"))?
                        .into()
                } else {
                    alloca.into()
                }
            }
            _ => self.codegen_expression(object)?,
        };

        let llvm_struct =
            self.type_mapper
                .get_struct(&owner_name)
                .ok_or(CodegenError::Internal {
                    message: format!("Unknown struct type: '{}'", owner_name),
                })?;

        let obj_ptr = if obj_value.is_pointer_value() {
            obj_value.into_pointer_value()
        } else {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_FIELD_ON_NON_POINTER.to_string(),
            });
        };

        let field_ptr = self
            .builder
            .build_struct_gep(llvm_struct, obj_ptr, field_index, field_name)
            .map_err(|_| CodegenError::LlvmError {
                message: format!("Failed to get field pointer: {}", field_name),
            })?;

        let llvm_field_type = self.type_mapper.map_type(&field_type)?;

        self.builder
            .build_load(llvm_field_type, field_ptr, field_name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_LOAD_FIELD))
    }

    /// Codegen MethodCall: call a method on a struct/class instance.
    pub fn codegen_method_call(
        &mut self,
        object: &Expression,
        method_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Codegen the object
        let obj_value = self.codegen_expression(object)?;

        // Get the object's type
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

        // Codegen arguments (with self as first argument)
        let mut arg_values = vec![obj_value];
        for arg in args {
            arg_values.push(self.codegen_expression(arg)?);
        }

        // Call the function
        let arg_refs: Vec<_> = arg_values.iter().map(|v| (*v).into()).collect();
        let call_site = self
            .builder
            .build_call(func, &arg_refs, method_name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_METHOD))?;

        // Void methods (e.g. `fn reset() : void`) have no LLVM return
        // value; statement-position calls (`acc.reset();`) happily
        // discard the placeholder below, and codegen never reaches
        // here from a value-consuming context for a void method
        // because sema types the overall expression as Void.
        Ok(call_site
            .try_as_basic_value()
            .left()
            .unwrap_or_else(|| self.context.i32_type().const_zero().into()))
    }

    /// Codegen New: allocate and construct a new instance on the heap.
    pub fn codegen_new(
        &mut self,
        class_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Verify the class type exists
        self.type_mapper
            .get_struct(class_name)
            .ok_or(CodegenError::Internal {
                message: format!("Unknown class type: '{}'", class_name),
            })?;

        // Calculate the size of the class
        let size = self.type_mapper.size_of_type(&axle_ast::AxleType::Named {
            name: class_name.to_string(),
            generic_args: vec![],
        });

        // If size is 0 (not registered), error — type size must be known
        if size == 0 {
            return Err(CodegenError::Internal {
                message: format!(
                    "Cannot allocate '{}': type size unknown (register fields first)",
                    class_name
                ),
            });
        }
        let alloc_size = size;

        // Call malloc to allocate on the heap
        let size_val = self.context.i64_type().const_int(alloc_size, false);
        let raw_ptr = self.call_runtime_fn_returning_value(
            fn_name::MALLOC,
            &[size_val.into()],
            "new_ptr",
            error_messages::ERR_FAILED_MALLOC,
        )?;

        // Cast the raw pointer to the class type pointer
        let class_ptr = self
            .builder
            .build_bit_cast(
                raw_ptr.into_pointer_value(),
                self.context.ptr_type(Default::default()),
                class_name,
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BITCAST))?
            .into_pointer_value();

        // Look for constructor (mangled: ClassName_new)
        let constructor_name = format!("{}{}", class_name, labels::CONSTRUCTOR_SUFFIX);
        if let Some(constructor) = self.functions.get(&constructor_name).copied() {
            // Call constructor with instance as first argument
            let mut arg_values = vec![class_ptr.into()];
            for arg in args {
                arg_values.push(self.codegen_expression(arg)?);
            }

            let arg_refs: Vec<_> = arg_values.iter().map(|v| (*v).into()).collect();
            self.builder
                .build_call(constructor, &arg_refs, &constructor_name)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_CONSTRUCTOR))?;
        }

        Ok(class_ptr.into())
    }

    /// Walk the inheritance chain to resolve a method's LLVM function.
    ///
    /// Starts at `struct_name` and, for each class in the chain,
    /// looks for `ClassName_method` in the codegen's `functions` map.
    /// Returns the first hit — mirrors
    /// `axle_sema::analyzer::pass2_resolution::expr_method_call::lookup_method_symbol`.
    fn resolve_inherited_method(
        &self,
        struct_name: &str,
        method_name: &str,
    ) -> Option<inkwell::values::FunctionValue<'ctx>> {
        let mut current = Some(struct_name.to_string());
        while let Some(name) = current {
            let candidate = format!("{}_{}", name, method_name);
            if let Some(f) = self.functions.get(&candidate).copied() {
                return Some(f);
            }
            current = self.type_mapper.get_class_parent(&name);
        }
        None
    }

    /// Helper: Find field index by name in a struct declaration.
    pub fn find_field_index(
        &self,
        struct_name: &str,
        field_name: &str,
    ) -> Result<u32, CodegenError> {
        // For classes, field index is offset by 1 (vtable ptr is at index 0)
        // This is handled transparently by TypeMapper because we registered fields without the vtable
        self.type_mapper
            .get_field_index(struct_name, field_name)
            .ok_or(CodegenError::Internal {
                message: format!("Field not found: {}.{}", struct_name, field_name),
            })
    }

    /// Helper: Get the type of a field in a struct.
    pub(crate) fn get_field_type(
        &self,
        struct_name: &str,
        field_name: &str,
    ) -> Result<axle_ast::AxleType, CodegenError> {
        self.type_mapper
            .get_field_type_by_name(struct_name, field_name)
            .ok_or(CodegenError::Internal {
                message: format!("Field type not found: {}.{}", struct_name, field_name),
            })
    }

    /// Codegen super call: calls parent class constructor with arguments.
    pub(crate) fn codegen_super_call(
        &mut self,
        args: &[axle_ast::Expression],
        _span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        // Look up `self` in scope (should exist in constructors)
        let self_ptr = self
            .scope
            .lookup(labels::SELF)
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_SUPER_NO_SELF.to_string(),
            })?;

        // Get the type of self from current function name
        // Constructors are named ClassName_new, so extract ClassName
        let current_fn = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_SUPER_OUTSIDE_FUNCTION.to_string(),
        })?;

        let fn_name = current_fn.get_name().to_string_lossy().to_string();

        // Extract class name from ClassName_new
        let class_name = if fn_name.ends_with(labels::CONSTRUCTOR_SUFFIX) {
            fn_name[..fn_name.len() - labels::CONSTRUCTOR_SUFFIX.len()].to_string()
        } else {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_SUPER_OUTSIDE_CONSTRUCTOR.to_string(),
            });
        };

        // Look up parent class from TypeMapper
        let parent_class_name =
            self.type_mapper
                .get_class_parent(&class_name)
                .ok_or(CodegenError::Internal {
                    message: format!(
                        "super() call in class {} which has no parent class",
                        class_name
                    ),
                })?;

        // Look up parent constructor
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

        // Build argument list: self + all args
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId, Span, StructDecl, StructField, Visibility};
    use inkwell::context::Context;

    #[test]
    fn test_declare_struct_type() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let strct = StructDecl {
            name: "Point".to_string(),
            fields: vec![
                StructField {
                    name: "x".to_string(),
                    field_type: axle_ast::AxleType::I32,
                    annotations: vec![],
                    visibility: Visibility::Public,
                    is_shared: false,
                    mutability: axle_ast::Mutability::Mutable,
                    is_volatile: false,
                    span: Span::dummy(),
                },
                StructField {
                    name: "y".to_string(),
                    field_type: axle_ast::AxleType::I32,
                    annotations: vec![],
                    visibility: Visibility::Public,
                    is_shared: false,
                    mutability: axle_ast::Mutability::Mutable,
                    is_volatile: false,
                    span: Span::dummy(),
                },
            ],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };

        assert!(codegen.declare_struct_type(&strct).is_ok());
        assert!(codegen.type_mapper.get_struct("Point").is_some());
    }

    #[test]
    fn test_declare_class_type() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let cls = ClassDecl {
            is_abstract: false,
            name: "Animal".to_string(),
            base_class: None,
            interfaces: vec![],
            members: vec![],
            generic_params: vec![],
        };

        assert!(codegen.declare_class_type(&cls).is_ok());
        assert!(codegen.type_mapper.get_struct("Animal").is_some());
    }

    #[test]
    fn test_struct_init_basic() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for alloca
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        // Create a simple Point struct
        let strct = StructDecl {
            name: "Point".to_string(),
            fields: vec![StructField {
                name: "x".to_string(),
                field_type: axle_ast::AxleType::I32,
                annotations: vec![],
                visibility: Visibility::Public,
                is_shared: false,
                mutability: axle_ast::Mutability::Mutable,
                is_volatile: false,
                span: Span::dummy(),
            }],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };

        codegen.declare_struct_type(&strct).unwrap();

        // Create field init with type info
        let field_init = FieldInit {
            name: "x".to_string(),
            value: Expression::with_type(
                ExpressionKind::IntLiteral(42),
                Span::new(0, 2),
                axle_ast::AxleType::I32,
        NodeId::new(0),
            ),
            span: Span::dummy(),
        };

        // Try to codegen struct init
        let result = codegen.codegen_struct_init("Point", &[field_init]);
        assert!(result.is_ok());
    }
}
