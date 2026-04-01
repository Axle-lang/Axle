//! Abstract Syntax Tree definitions for Axle language.
//!
//! This crate defines all AST node types and fundamental types used throughout
//! the compiler pipeline.

pub mod declaration;
pub mod expression;
pub mod node_id;
pub mod pattern;
pub mod span;
pub mod statement;
pub mod types;
pub mod visitor;

// Re-export commonly used types
pub use declaration::{
    Annotation, AnnotationArg, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, FunctionDecl, GenericParam, ImportDecl, ImportItem,
    InterfaceDecl, InterfaceMethod, Mutability, Parameter, Program, StructDecl, StructField,
    TypeAliasDecl, VariableDecl,
};
pub use expression::{
    BinaryOp, Expression, ExpressionKind, FieldInit, LambdaBody, LambdaParam, StringPart, UnaryOp,
};
pub use node_id::NodeId;
pub use pattern::Pattern;
pub use span::Span;
pub use statement::{
    Block, CatchClause, MatchArm, ResourceDecl, Statement, StatementKind, SwitchCase,
};
pub use types::AxleType;
pub use visitor::{
    walk_block, walk_class, walk_declaration, walk_expression, walk_function, walk_interface,
    walk_program, walk_statement, walk_struct, walk_type, AstVisitor,
};

#[cfg(test)]
mod integration_tests {
    use super::*;

    #[test]
    fn test_create_simple_program() {
        let func = FunctionDecl {
            name: "main".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 2)),
            throws: vec![],
            is_synchronized: false,
            generic_params: vec![],
        };

        let decl = Declaration::new(
            DeclarationKind::Function(func),
            Span::new(0, 20),
            NodeId::new(0),
        );

        let program = Program::new(vec![decl], Span::new(0, 20));
        assert_eq!(program.declarations.len(), 1);
    }

    #[test]
    fn test_create_expression_tree() {
        let left = Expression::new(ExpressionKind::IntLiteral(10), Span::new(0, 2));
        let right = Expression::new(ExpressionKind::IntLiteral(20), Span::new(5, 7));

        let add = Expression::new(
            ExpressionKind::Binary {
                left: Box::new(left),
                op: BinaryOp::Add,
                right: Box::new(right),
            },
            Span::new(0, 7),
        );

        assert!(matches!(
            add.kind,
            ExpressionKind::Binary {
                op: BinaryOp::Add,
                ..
            }
        ));
    }

    #[test]
    fn test_create_function_with_parameters() {
        let param1 = Parameter {
            name: "x".to_string(),
            param_type: AxleType::I32,
            span: Span::new(9, 10),
        };

        let param2 = Parameter {
            name: "y".to_string(),
            param_type: AxleType::I32,
            span: Span::new(12, 13),
        };

        let func = FunctionDecl {
            name: "add".to_string(),
            params: vec![param1, param2],
            return_type: AxleType::I32,
            body: Block::empty(Span::new(20, 22)),
            throws: vec![],
            is_synchronized: false,
            generic_params: vec![],
        };

        assert_eq!(func.params.len(), 2);
        assert_eq!(func.return_type, AxleType::I32);
    }

    #[test]
    fn test_create_class_with_members() {
        let field = StructField {
            name: "x".to_string(),
            field_type: AxleType::F64,
            annotations: vec![],
            is_shared: false,
            span: Span::new(0, 1),
        };

        let class = ClassDecl {
            name: "Point".to_string(),
            base_class: None,
            interfaces: vec![],
            members: vec![ClassMember::Field(field)],
            generic_params: vec![],
        };

        assert_eq!(class.name, "Point");
        assert_eq!(class.members.len(), 1);
    }

    #[test]
    fn test_create_struct() {
        let field1 = StructField {
            name: "x".to_string(),
            field_type: AxleType::I32,
            annotations: vec![],
            is_shared: false,
            span: Span::new(0, 1),
        };

        let field2 = StructField {
            name: "y".to_string(),
            field_type: AxleType::I32,
            annotations: vec![],
            is_shared: false,
            span: Span::new(3, 4),
        };

        let strct = StructDecl {
            name: "Point".to_string(),
            fields: vec![field1, field2],
            generic_params: vec![],
        };

        assert_eq!(strct.fields.len(), 2);
    }

    #[test]
    fn test_visitor_trait() {
        struct SimpleVisitor;

        impl AstVisitor for SimpleVisitor {
            fn visit_program(&mut self, _: &Program) {}
            fn visit_declaration(&mut self, _: &Declaration) {}
            fn visit_function(&mut self, _: &FunctionDecl) {}
            fn visit_class(&mut self, _: &ClassDecl) {}
            fn visit_struct(&mut self, _: &StructDecl) {}
            fn visit_interface(&mut self, _: &InterfaceDecl) {}
            fn visit_statement(&mut self, _: &Statement) {}
            fn visit_expression(&mut self, _: &Expression) {}
            fn visit_type(&mut self, _: &AxleType) {}
            fn visit_block(&mut self, _: &Block) {}
        }

        let program = Program::empty(Span::new(0, 0));
        let mut visitor = SimpleVisitor;
        walk_program(&mut visitor, &program);
    }

    #[test]
    fn test_span_operations() {
        let span1 = Span::new(0, 5);
        let span2 = Span::new(3, 10);
        let merged = span1.merge(span2);

        assert_eq!(merged.start, 0);
        assert_eq!(merged.end, 10);
    }

    #[test]
    fn test_node_id_generation() {
        let mut id = NodeId::new(0);
        assert_eq!(id.next_id().raw(), 0);
        assert_eq!(id.next_id().raw(), 1);
        assert_eq!(id.next_id().raw(), 2);
    }

    #[test]
    fn test_generic_types() {
        let array_type = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: Some(10),
        };

        let ptr_type = AxleType::Pointer(Box::new(array_type));

        assert!(!ptr_type.is_primitive());
    }

    #[test]
    fn test_statement_construction() {
        let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2));

        let stmt = Statement::new(StatementKind::Expression(expr), Span::new(0, 2));

        assert!(matches!(stmt.kind, StatementKind::Expression(_)));
    }
}
