use crate::declaration::{
    Annotation, ClassDecl, ClassMember, Declaration, DeclarationKind, EnumDecl, FunctionDecl,
    ImplSelfBody, StructDecl, TraitDecl, TypePattern,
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
        DeclarationKind::Trait(t) => walk_trait(visitor, t),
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
        DeclarationKind::Use(u) => visitor.visit_use(u),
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
    // `when T: … { fn … }` conditional methods are real bodies gated on a
    // bound; a walk that skipped them would silently miss their parameter
    // / return types and statements (e.g. an LSP or bound-verification
    // pass walking the AST).
    for when_block in &class.when_blocks {
        for method in &when_block.methods {
            walk_function(visitor, method);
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

pub fn walk_trait(visitor: &mut dyn AstVisitor, trait_decl: &TraitDecl) {
    visitor.visit_trait(trait_decl);
    // Supertraits are listed after `:` (`trait Display : Show`); each is a
    // real type reference an LSP / bound-verification pass must see.
    for supertrait in &trait_decl.supertraits {
        walk_type(visitor, supertrait);
    }
    for method in &trait_decl.methods {
        for param in &method.params {
            walk_type(visitor, &param.param_type);
        }
        walk_type(visitor, &method.return_type);
        for thrown in &method.throws {
            walk_type(visitor, thrown);
        }
        if let Some(body) = &method.default_body {
            walk_block(visitor, body);
        }
    }
    // The central `impl Self { Type => body }` table: each branch carries a
    // type pattern (with real type references) and either an inline
    // expression or block body. A walk that skipped them would miss those
    // sub-nodes entirely.
    for branch in &trait_decl.impl_self {
        walk_type_pattern(visitor, &branch.pattern);
        match &branch.body {
            ImplSelfBody::Expr(expr) => walk_expression(visitor, expr),
            ImplSelfBody::Block(block) => walk_block(visitor, block),
            // Delegation names a function and `unsupported` carries only a
            // message string — neither holds a walkable sub-node.
            ImplSelfBody::Delegate(_) | ImplSelfBody::Unsupported(_) => {}
        }
    }
}

/// Walk the type references held by a type-level pattern — the left side of
/// an `impl Self` branch or a `match type` arm. `Wildcard` holds none; the
/// other forms carry one or more bound types sema must resolve.
pub fn walk_type_pattern(visitor: &mut dyn AstVisitor, pattern: &TypePattern) {
    match pattern {
        TypePattern::Type(ty) => walk_type(visitor, ty),
        TypePattern::AnyOf(types) => {
            for ty in types {
                walk_type(visitor, ty);
            }
        }
        TypePattern::Wildcard => {}
        TypePattern::WildcardWhere(bounds) => {
            for bound in bounds {
                walk_type(visitor, bound);
            }
        }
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
