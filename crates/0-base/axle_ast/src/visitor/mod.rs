use crate::declaration::{
    Annotation, ClassDecl, Declaration, EnumDecl, ExceptionDecl, FunctionDecl, StructDecl,
    TraitDecl, UseDecl,
};
use crate::expression::Expression;
use crate::pattern::Pattern;
use crate::program::Program;
use crate::statement::{Block, Statement};
use crate::types::AxleType;

pub mod walk_declarations;
pub mod walk_expressions;
pub mod walk_statements;

pub use walk_declarations::{
    walk_annotation, walk_class, walk_declaration, walk_enum, walk_function, walk_program,
    walk_struct, walk_trait, walk_type_pattern,
};
pub use walk_expressions::{walk_expression, walk_type};
pub use walk_statements::{
    walk_block, walk_pattern, walk_statement, walk_stmt_tree, walk_stmt_tree_with_recursion,
    StatementVisitor,
};

/// Trait for traversing the AST without modifying it.
/// Implemented by each compiler pass (type-checker, safety analysis, codegen).
pub trait AstVisitor {
    fn visit_program(&mut self, program: &Program);
    fn visit_declaration(&mut self, decl: &Declaration);
    fn visit_function(&mut self, func: &FunctionDecl);
    fn visit_class(&mut self, _class: &ClassDecl) {}
    fn visit_exception(&mut self, _exception: &ExceptionDecl) {}
    fn visit_struct(&mut self, _strct: &StructDecl) {}
    fn visit_trait(&mut self, _trait_decl: &TraitDecl) {}
    fn visit_enum(&mut self, _enum_decl: &EnumDecl) {}
    fn visit_use(&mut self, _use_decl: &UseDecl) {}
    fn visit_statement(&mut self, stmt: &Statement);
    fn visit_expression(&mut self, expr: &Expression);
    fn visit_type(&mut self, ty: &AxleType);
    fn visit_block(&mut self, block: &Block);
    fn visit_pattern(&mut self, _pattern: &Pattern) {}
    fn visit_annotation(&mut self, _annotation: &Annotation) {}
}
