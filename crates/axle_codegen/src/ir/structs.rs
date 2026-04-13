use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::expression::FieldInit;
use axle_ast::{ClassDecl, ClassMember, Expression, StructDecl};
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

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

        // Create opaque struct type and set body
        let struct_type = self.context.opaque_struct_type(&s.name);
        struct_type.set_body(&field_types, false); // false = not packed

        // Register in type mapper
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

        // Create opaque struct type and set body
        let struct_type = self.context.opaque_struct_type(&c.name);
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
                .register_class_parent(c.name.clone(), parent.clone());
        }

        // Declare constructor as a function with implicit first parameter for 'this'
        for member in &c.members {
            if let ClassMember::Constructor(ctor) = member {
                // Create function name: ClassName_new
                let ctor_name = format!("{}{}", c.name, crate::ir::labels::CONSTRUCTOR_SUFFIX);

                // Build parameter list: first param is 'this' (pointer to the class)
                let class_ptr_type = axle_ast::AxleType::Pointer(Box::new(axle_ast::AxleType::Named {
                    name: c.name.clone(),
                    generic_args: vec![],
                }));

                let mut ctor_params = vec![axle_ast::Parameter {
                    name: crate::ir::labels::SELF.to_string(),
                    param_type: class_ptr_type,
                    ownership: axle_ast::declaration::OwnershipKind::Borrowed,
                    span: axle_common::Span::dummy(),
                }];

                // Add user-provided parameters
                ctor_params.extend(ctor.params.clone());

                // Create a FunctionDecl from the constructor
                let ctor_func = axle_ast::FunctionDecl {
                    name: ctor_name.clone(),
                    params: ctor_params,
                    return_type: axle_ast::AxleType::Void,
                    body: ctor.body.clone(),
                    throws: vec![],
                    is_synchronized: false,
                    is_async: false,
                    is_native: false,
                    generic_params: vec![],
                };

                // Declare the constructor signature first
                self.declare_function(&ctor_func)?;
                // Store for codegen in Pass 3
                self.pending_constructors.push(ctor_func);
            }
        }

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

        // Allocate struct on the stack
        let alloca = self
            .builder
            .build_alloca(struct_type, labels::STRUCT_ALLOCA)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOC_STRUCT))?;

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
    pub fn codegen_field_access(
        &mut self,
        object: &Expression,
        field_name: &str,
        struct_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Codegen the object expression
        let obj_value = self.codegen_expression(object)?;

        // Get the struct name from the type
        let struct_name = self.type_mapper.extract_named_type_name(struct_type)?;

        // Get the LLVM struct type
        let llvm_struct =
            self.type_mapper
                .get_struct(&struct_name)
                .ok_or(CodegenError::Internal {
                    message: format!("Unknown struct type: '{}'", struct_name),
                })?;

        // Find field index by name (look up in struct declaration)
        // For now, we'll assume fields are indexed in order
        // TODO: Better: cache field index mapping in TypeMapper
        let field_index = self.find_field_index(&struct_name, field_name)?;

        // Convert object to pointer if it's a struct value
        let obj_ptr = if obj_value.is_pointer_value() {
            obj_value.into_pointer_value()
        } else {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_FIELD_ON_NON_POINTER.to_string(),
            });
        };

        // GEP to the field
        let field_ptr = self
            .builder
            .build_struct_gep(llvm_struct, obj_ptr, field_index, field_name)
            .map_err(|_| CodegenError::LlvmError {
                message: format!("Failed to get field pointer: {}", field_name),
            })?;

        // Load the field value
        let field_type = self.get_field_type(&struct_name, field_name)?;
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

        // Extract struct name from the type
        let struct_name = match &obj_type {
            axle_ast::AxleType::Named { name, .. } => name.clone(),
            _ => return Err(internal_err(error_messages::ERR_METHOD_ON_NON_STRUCT)),
        };

        // Mangle method name: StructName_methodName
        let mangled_name = format!("{}_{}", struct_name, method_name);

        // Look up the function
        let func = self
            .functions
            .get(&mangled_name)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("Unknown method: {}", mangled_name),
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

        call_site
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_METHOD_CALL_VOID.to_string(),
            })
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

    /// Helper: Bind destructured tuple/struct elements to variable names.
    /// For `for ([x, y] of pairs)`, extract field 0 to x, field 1 to y, etc.
    /// Destructure a tuple into named bindings.
    fn bind_destructured_tuple(
        &mut self,
        field_types: &[axle_ast::AxleType],
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        if names.len() != field_types.len() {
            return Err(CodegenError::Internal {
                message: format!(
                    "Destructuring mismatch: {} names but {} tuple elements",
                    names.len(),
                    field_types.len()
                ),
            });
        }

        // Extract and bind each tuple field
        let tuple_type = axle_ast::AxleType::Tuple(field_types.to_vec());
        let tuple_struct_type = self.type_mapper.map_type(&tuple_type)?;
        let tuple_struct = tuple_struct_type.into_struct_type();

        // elem_value should be a pointer to the tuple struct on the stack
        let tuple_ptr = if elem_value.is_pointer_value() {
            elem_value.into_pointer_value()
        } else {
            // If it's not a pointer, we need to allocate and store it
            let alloca = self
                .builder
                .build_alloca(tuple_struct, labels::DESTRUCTURE_TUPLE_ALLOCA)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOC_DESTRUCTURE_TUPLE))?;
            self.builder
                .build_store(alloca, elem_value)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_TUPLE_DESTRUCTURE))?;
            alloca
        };

        // Extract and bind each field
        for (i, (name, field_type)) in names.iter().zip(field_types.iter()).enumerate() {
            let field_ptr = self
                .builder
                .build_struct_gep(
                    tuple_struct,
                    tuple_ptr,
                    i as u32,
                    &format!("destructure_{}", name),
                )
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to extract destructure field: {}", name),
                })?;

            let field_llvm_type = self.type_mapper.map_type(field_type)?;
            let field_val = self
                .builder
                .build_load(field_llvm_type, field_ptr, name)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to load destructure field: {}", name),
                })?;

            // Allocate and store the field value
            let var_alloca = self.create_entry_block_alloca(name, field_type)?;
            self.builder
                .build_store(var_alloca, field_val)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to store destructure field: {}", name),
                })?;
            self.scope.define(name.clone(), var_alloca);
        }
        Ok(())
    }

    /// Destructure a struct (by name) into named bindings.
    fn bind_destructured_struct(
        &mut self,
        struct_name: &str,
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        // Handle struct types by name
        let struct_type = self
            .type_mapper
            .get_struct(struct_name)
            .ok_or(CodegenError::Internal {
                message: format!("Unknown struct type for destructuring: {}", struct_name),
            })?;

        // Convert elem_value to a pointer if needed
        let struct_ptr = if elem_value.is_pointer_value() {
            elem_value.into_pointer_value()
        } else {
            // If it's not a pointer, allocate and store it
            let alloca = self
                .builder
                .build_alloca(struct_type, labels::DESTRUCTURE_STRUCT_ALLOCA)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOC_DESTRUCTURE_STRUCT))?;
            self.builder
                .build_store(alloca, elem_value)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_STRUCT_DESTRUCTURE))?;
            alloca
        };

        // Extract and bind each field in order
        for (i, name) in names.iter().enumerate() {
            // Lookup the field type by name
            let field_type = self
                .type_mapper
                .get_field_type_by_name(struct_name, name)
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("Unknown field '{}' on struct '{}'", name, struct_name),
                })?;

            let field_ptr = self
                .builder
                .build_struct_gep(
                    struct_type,
                    struct_ptr,
                    i as u32,
                    &format!("destructure_{}", name),
                )
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to extract destructure field: {}", name),
                })?;

            // Load the field value using its actual type
            let llvm_field_type = self.type_mapper.map_type(&field_type)?;
            let field_val = self
                .builder
                .build_load(llvm_field_type, field_ptr, name)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to load destructure field: {}", name),
                })?;

            // Allocate and store the field value
            let var_alloca = self.create_entry_block_alloca(name, &field_type)?;
            self.builder
                .build_store(var_alloca, field_val)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to store destructure field: {}", name),
                })?;
            self.scope.define(name.clone(), var_alloca);
        }
        Ok(())
    }

    /// Dispatch destructuring to tuple or struct handler based on type.
    pub fn bind_destructured_value(
        &mut self,
        elem_type: &axle_ast::AxleType,
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        match elem_type {
            axle_ast::AxleType::Tuple(field_types) => {
                self.bind_destructured_tuple(field_types, elem_value, names)
            }
            axle_ast::AxleType::Named {
                name: struct_name, ..
            } => self.bind_destructured_struct(struct_name, elem_value, names),
            _ => Err(CodegenError::Internal {
                message: format!("Cannot destructure non-tuple type: {:?}", elem_type),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, Span, StructDecl, StructField, Visibility};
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
            ),
            span: Span::dummy(),
        };

        // Try to codegen struct init
        let result = codegen.codegen_struct_init("Point", &[field_init]);
        assert!(result.is_ok());
    }
}
