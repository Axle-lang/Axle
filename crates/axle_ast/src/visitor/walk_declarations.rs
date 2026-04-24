use crate::declaration::{
    Annotation, ClassDecl, ClassMember, Declaration, DeclarationKind, EnumDecl, FunctionDecl,
    ImplBlockDecl, InterfaceDecl, StructDecl,
};
use crate::program::Program;

use super::{walk_block, walk_expression, walk_type, AstVisitor};

pub fn walk_program(visitor: &mut dyn AstVisitor, program: &Program) {
    visitor.visit_program(program);
    for decl in &program.declarations {
        walk_declaration(visitor, decl);
    }
}

pub fn walk_declaration(visitor: &mut dyn AstVisitor, decl: &Declaration) {
    visitor.visit_declaration(decl);
    match &decl.kind {
        DeclarationKind::Function(f) => walk_function(visitor, f),
        DeclarationKind::Class(c) => walk_class(visitor, c),
        DeclarationKind::Struct(s) => walk_struct(visitor, s),
        DeclarationKind::Interface(i) => walk_interface(visitor, i),
        DeclarationKind::Enum(e) => walk_enum(visitor, e),
        DeclarationKind::Variable(v) => {
            if let Some(ty) = &v.var_type {
                walk_type(visitor, ty);
            }
            if let Some(init) = &v.initializer {
                walk_expression(visitor, init);
            }
        }
        DeclarationKind::TypeAlias(ta) => {
            walk_type(visitor, &ta.target);
        }
        DeclarationKind::Import(imp) => visitor.visit_import(imp),
        DeclarationKind::Use(u) => visitor.visit_use(u),
        DeclarationKind::ExportList(items) => visitor.visit_export_list(items),
        DeclarationKind::ImplBlock(impl_block) => walk_impl_block(visitor, impl_block),
    }
    for ann in &decl.annotations {
        walk_annotation(visitor, ann);
    }
}

pub fn walk_function(visitor: &mut dyn AstVisitor, func: &FunctionDecl) {
    visitor.visit_function(func);
    for param in &func.params {
        walk_type(visitor, &param.param_type);
    }
    walk_type(visitor, &func.return_type);
    walk_block(visitor, &func.body);
}

pub fn walk_class(visitor: &mut dyn AstVisitor, class: &ClassDecl) {
    visitor.visit_class(class);
    for member in &class.members {
        match member {
            ClassMember::Field(field) => {
                walk_type(visitor, &field.field_type);
            }
            ClassMember::Method(method) => {
                walk_function(visitor, method);
            }
            ClassMember::Constructor(ctor) => {
                for param in &ctor.params {
                    walk_type(visitor, &param.param_type);
                }
                walk_block(visitor, &ctor.body);
            }
            ClassMember::Destructor(body) => {
                walk_block(visitor, body);
            }
        }
    }
}

pub fn walk_struct(visitor: &mut dyn AstVisitor, strct: &StructDecl) {
    visitor.visit_struct(strct);
    for method in &strct.methods {
        walk_function(visitor, method);
    }
    for field in &strct.fields {
        walk_type(visitor, &field.field_type);
    }
}

pub fn walk_interface(visitor: &mut dyn AstVisitor, iface: &InterfaceDecl) {
    visitor.visit_interface(iface);
    for method in &iface.methods {
        for param in &method.params {
            walk_type(visitor, &param.param_type);
        }
        walk_type(visitor, &method.return_type);
    }
}

pub fn walk_enum(visitor: &mut dyn AstVisitor, enum_decl: &EnumDecl) {
    visitor.visit_enum(enum_decl);
    for variant in &enum_decl.variants {
        for field in &variant.fields {
            walk_type(visitor, field);
        }
    }
}

pub fn walk_impl_block(visitor: &mut dyn AstVisitor, impl_block: &ImplBlockDecl) {
    visitor.visit_impl_block(impl_block);
    for method in &impl_block.methods {
        walk_function(visitor, method);
    }
}

pub fn walk_annotation(visitor: &mut dyn AstVisitor, annotation: &Annotation) {
    visitor.visit_annotation(annotation);
    for arg in &annotation.args {
        match arg {
            crate::declaration::AnnotationArg::Named { name: _, value } => {
                walk_expression(visitor, value);
            }
            crate::declaration::AnnotationArg::Positional(value) => {
                walk_expression(visitor, value);
            }
        }
    }
}
