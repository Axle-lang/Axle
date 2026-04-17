//! Type declarations — LLVM struct type creation for `struct` / `class`
//! AST nodes.
//!
//! Struct-literal construction, field access, method dispatch, `new`
//! allocation and `super` calls each live in their own sibling module
//! under `ir/` so this file stays focused on layout/registration.

use crate::codegen::Codegen;
use crate::error::CodegenError;
use crate::helpers::name_mangling::mangle_type_name;
use axle_ast::{ClassDecl, ClassMember, StructDecl};

impl<'ctx> Codegen<'ctx> {
    /// Declare a struct type: create LLVM struct type and register it.
    pub fn declare_struct_type(&mut self, s: &StructDecl) -> Result<(), CodegenError> {
        // Map field types to LLVM types.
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

        // Register field metadata (for field lookup).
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
        // First field: vtable pointer.
        let ptr_type = self.context.ptr_type(Default::default());
        let mut field_types = vec![ptr_type.into()];

        // Collect remaining field types from ClassMember::Field and register field metadata.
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

        // Register in type mapper.
        self.type_mapper
            .register_struct(c.name.clone(), struct_type);
        // Mark as class (has vtable pointer).
        self.type_mapper.mark_as_class(c.name.clone());

        // Register field metadata (fields start at index 1 because index 0 is vtable ptr).
        // Use register_class_fields to include vtable size in the total.
        self.type_mapper
            .register_class_fields(c.name.clone(), field_metadata);

        // Register parent class if present.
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

        // TODO: Generate vtable for methods (Phase 8 after we have function pointers).

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::codegen::Codegen;
    use axle_ast::{ClassDecl, Span, StructDecl, StructField, Visibility};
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
}
