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
pub use pattern::{ForPattern, Pattern};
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
            is_async: false,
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
            is_async: false,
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
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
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

    // ============ EXPRESSION VARIANTS ============

    #[test]
    fn test_expression_literals() {
        let int_lit = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2));
        assert!(matches!(int_lit.kind, ExpressionKind::IntLiteral(42)));

        let float_lit = Expression::new(ExpressionKind::FloatLiteral(3.14), Span::new(0, 4));
        assert!(matches!(float_lit.kind, ExpressionKind::FloatLiteral(_)));

        let string_lit = Expression::new(
            ExpressionKind::StringLiteral("hello".to_string()),
            Span::new(0, 7),
        );
        assert!(matches!(string_lit.kind, ExpressionKind::StringLiteral(_)));

        let bool_lit = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4));
        assert!(matches!(bool_lit.kind, ExpressionKind::BoolLiteral(true)));

        let char_lit = Expression::new(ExpressionKind::CharLiteral('a'), Span::new(0, 3));
        assert!(matches!(char_lit.kind, ExpressionKind::CharLiteral('a')));

        let null_lit = Expression::new(ExpressionKind::NullLiteral, Span::new(0, 4));
        assert!(matches!(null_lit.kind, ExpressionKind::NullLiteral));
    }

    #[test]
    fn test_expression_unary_operations() {
        let expr = Expression::new(ExpressionKind::IntLiteral(5), Span::new(0, 1));
        let negate = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(expr),
            },
            Span::new(0, 2),
        );
        assert!(matches!(
            negate.kind,
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                ..
            }
        ));
    }

    #[test]
    fn test_expression_ternary() {
        let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4));
        let then_expr = Expression::new(ExpressionKind::IntLiteral(1), Span::new(7, 8));
        let else_expr = Expression::new(ExpressionKind::IntLiteral(2), Span::new(11, 12));

        let ternary = Expression::new(
            ExpressionKind::Ternary {
                condition: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            Span::new(0, 12),
        );

        assert!(matches!(ternary.kind, ExpressionKind::Ternary { .. }));
    }

    #[test]
    fn test_expression_function_call() {
        let callee = Expression::new(
            ExpressionKind::Identifier("foo".to_string()),
            Span::new(0, 3),
        );
        let arg1 = Expression::new(ExpressionKind::IntLiteral(1), Span::new(4, 5));
        let arg2 = Expression::new(ExpressionKind::IntLiteral(2), Span::new(7, 8));

        let call = Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(callee),
                args: vec![arg1, arg2],
                generic_args: vec![],
            },
            Span::new(0, 9),
        );

        assert!(matches!(call.kind, ExpressionKind::FunctionCall { .. }));
    }

    #[test]
    fn test_expression_array_init() {
        let elem1 = Expression::new(ExpressionKind::IntLiteral(1), Span::new(1, 2));
        let elem2 = Expression::new(ExpressionKind::IntLiteral(2), Span::new(4, 5));

        let array = Expression::new(
            ExpressionKind::ArrayInit(vec![elem1, elem2]),
            Span::new(0, 6),
        );

        assert!(matches!(array.kind, ExpressionKind::ArrayInit(_)));
    }

    #[test]
    fn test_expression_struct_init() {
        let field_init = FieldInit {
            name: "x".to_string(),
            value: Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2)),
            span: Span::new(0, 2),
        };

        let struct_init = Expression::new(
            ExpressionKind::StructInit {
                name: "Point".to_string(),
                fields: vec![field_init],
            },
            Span::new(0, 10),
        );

        assert!(matches!(
            struct_init.kind,
            ExpressionKind::StructInit { .. }
        ));
    }

    // ============ STATEMENT VARIANTS ============

    #[test]
    fn test_statement_variable_decl() {
        let var_decl = VariableDecl {
            name: "x".to_string(),
            var_type: Some(AxleType::I32),
            mutability: Mutability::Mutable,
            initializer: Some(Expression::new(
                ExpressionKind::IntLiteral(42),
                Span::new(0, 2),
            )),
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
        };

        let stmt = Statement::new(StatementKind::VariableDecl(var_decl), Span::new(0, 10));
        assert!(matches!(stmt.kind, StatementKind::VariableDecl(_)));
    }

    #[test]
    fn test_statement_if_else() {
        let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4));
        let then_block = Block::empty(Span::new(5, 7));
        let else_block = Block::empty(Span::new(10, 12));

        let if_stmt = Statement::new(
            StatementKind::If {
                condition: cond,
                then_block,
                else_block: Some(else_block),
                else_if: None,
            },
            Span::new(0, 12),
        );

        assert!(matches!(if_stmt.kind, StatementKind::If { .. }));
    }

    #[test]
    fn test_statement_for_loop() {
        let init = Statement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(0),
                Span::new(0, 1),
            )),
            Span::new(0, 1),
        );
        let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4));
        let body = Block::empty(Span::new(0, 2));

        let for_stmt = Statement::new(
            StatementKind::ForLoop {
                init: Some(Box::new(init)),
                condition: Some(cond),
                update: None,
                body,
            },
            Span::new(0, 10),
        );

        assert!(matches!(for_stmt.kind, StatementKind::ForLoop { .. }));
    }

    #[test]
    fn test_statement_for_of_loop() {
        let iterable = Expression::new(
            ExpressionKind::Identifier("items".to_string()),
            Span::new(0, 5),
        );
        let body = Block::empty(Span::new(0, 2));

        let for_of_stmt = Statement::new(
            StatementKind::ForOf {
                pattern: ForPattern::Identifier("item".to_string()),
                iterable,
                body,
            },
            Span::new(0, 10),
        );

        assert!(matches!(for_of_stmt.kind, StatementKind::ForOf { .. }));
    }

    #[test]
    fn test_statement_for_in_loop() {
        let iterable = Expression::new(
            ExpressionKind::Identifier("items".to_string()),
            Span::new(0, 5),
        );
        let body = Block::empty(Span::new(0, 2));

        let for_in_stmt = Statement::new(
            StatementKind::ForIn {
                pattern: ForPattern::Identifier("index".to_string()),
                iterable,
                body,
            },
            Span::new(0, 10),
        );

        assert!(matches!(for_in_stmt.kind, StatementKind::ForIn { .. }));
    }

    #[test]
    fn test_statement_for_of_destructure() {
        let iterable = Expression::new(
            ExpressionKind::Identifier("entries".to_string()),
            Span::new(0, 7),
        );
        let body = Block::empty(Span::new(0, 2));

        let for_of_stmt = Statement::new(
            StatementKind::ForOf {
                pattern: ForPattern::Destructure(vec!["key".to_string(), "value".to_string()]),
                iterable,
                body,
            },
            Span::new(0, 10),
        );

        assert!(matches!(for_of_stmt.kind, StatementKind::ForOf { .. }));
    }

    #[test]
    fn test_statement_while_loop() {
        let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4));
        let body = Block::empty(Span::new(0, 2));

        let while_stmt = Statement::new(
            StatementKind::While {
                condition: cond,
                body,
            },
            Span::new(0, 10),
        );

        assert!(matches!(while_stmt.kind, StatementKind::While { .. }));
    }

    #[test]
    fn test_statement_return() {
        let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2));
        let return_stmt = Statement::new(StatementKind::Return(Some(expr)), Span::new(0, 8));

        assert!(matches!(return_stmt.kind, StatementKind::Return(Some(_))));
    }

    #[test]
    fn test_statement_break_continue() {
        let break_stmt = Statement::new(StatementKind::Break, Span::new(0, 5));
        assert!(matches!(break_stmt.kind, StatementKind::Break));

        let continue_stmt = Statement::new(StatementKind::Continue, Span::new(0, 8));
        assert!(matches!(continue_stmt.kind, StatementKind::Continue));
    }

    #[test]
    fn test_statement_defer() {
        let expr = Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(Expression::new(
                    ExpressionKind::Identifier("cleanup".to_string()),
                    Span::new(0, 7),
                )),
                args: vec![],
                generic_args: vec![],
            },
            Span::new(0, 9),
        );
        let defer_stmt = Statement::new(
            StatementKind::Defer(Box::new(Statement::new(
                StatementKind::Expression(expr),
                Span::new(0, 9),
            ))),
            Span::new(0, 9),
        );

        assert!(matches!(defer_stmt.kind, StatementKind::Defer(_)));
    }

    #[test]
    fn test_statement_throw() {
        let expr = Expression::new(
            ExpressionKind::Identifier("error".to_string()),
            Span::new(0, 5),
        );
        let throw_stmt = Statement::new(StatementKind::Throw(expr), Span::new(0, 10));

        assert!(matches!(throw_stmt.kind, StatementKind::Throw(_)));
    }

    #[test]
    fn test_statement_try_catch() {
        let try_block = Block::empty(Span::new(0, 2));
        let catch_block = Block::empty(Span::new(5, 7));

        let catch_clause = CatchClause {
            exception_type: AxleType::Named {
                name: "IOException".to_string(),
                generic_args: vec![],
            },
            variable_name: "e".to_string(),
            body: catch_block,
            span: Span::new(5, 7),
        };

        let try_catch_stmt = Statement::new(
            StatementKind::TryCatch {
                try_block,
                catches: vec![catch_clause],
            },
            Span::new(0, 10),
        );

        assert!(matches!(
            try_catch_stmt.kind,
            StatementKind::TryCatch { .. }
        ));
    }

    #[test]
    fn test_statement_block() {
        let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2));
        let stmt = Statement::new(StatementKind::Expression(expr), Span::new(0, 2));
        let block = Block::new(vec![stmt], Span::new(0, 4));

        let block_stmt = Statement::new(StatementKind::Block(Box::new(block)), Span::new(0, 4));

        assert!(matches!(block_stmt.kind, StatementKind::Block(_)));
    }

    // ============ DECLARATION VARIANTS ============

    #[test]
    fn test_declaration_function() {
        let func = FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 2)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            generic_params: vec![],
        };

        let decl = Declaration::new(
            DeclarationKind::Function(func),
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(decl.kind, DeclarationKind::Function(_)));
    }

    #[test]
    fn test_declaration_struct() {
        let field = StructField {
            name: "x".to_string(),
            field_type: AxleType::I32,
            annotations: vec![],
            is_shared: false,
            span: Span::new(0, 1),
        };

        let strct = StructDecl {
            name: "Point".to_string(),
            fields: vec![field],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };

        let decl = Declaration::new(
            DeclarationKind::Struct(strct),
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(decl.kind, DeclarationKind::Struct(_)));
    }

    #[test]
    fn test_declaration_class() {
        let class = ClassDecl {
            name: "MyClass".to_string(),
            base_class: None,
            interfaces: vec![],
            members: vec![],
            generic_params: vec![],
        };

        let decl = Declaration::new(
            DeclarationKind::Class(class),
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(decl.kind, DeclarationKind::Class(_)));
    }

    #[test]
    fn test_declaration_enum() {
        let variant = EnumVariant {
            name: "Red".to_string(),
            fields: vec![],
            span: Span::new(0, 3),
        };

        let enm = EnumDecl {
            name: "Color".to_string(),
            variants: vec![variant],
        };

        let decl = Declaration::new(DeclarationKind::Enum(enm), Span::new(0, 10), NodeId::new(0));
        assert!(matches!(decl.kind, DeclarationKind::Enum(_)));
    }

    #[test]
    fn test_declaration_interface() {
        let method = InterfaceMethod {
            name: "draw".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            throws: vec![],
            span: Span::new(0, 4),
        };

        let interface = InterfaceDecl {
            name: "Drawable".to_string(),
            methods: vec![method],
            generic_params: vec![],
        };

        let decl = Declaration::new(
            DeclarationKind::Interface(interface),
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(decl.kind, DeclarationKind::Interface(_)));
    }

    #[test]
    fn test_declaration_import() {
        let import_item = ImportItem {
            name: "ArrayList".to_string(),
            alias: None,
        };

        let import = ImportDecl {
            items: vec![import_item],
            source: "std/collections".to_string(),
        };

        let decl = Declaration::new(
            DeclarationKind::Import(import),
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(decl.kind, DeclarationKind::Import(_)));
    }

    #[test]
    fn test_declaration_variable() {
        let var = VariableDecl {
            name: "x".to_string(),
            var_type: Some(AxleType::I32),
            mutability: Mutability::Mutable,
            initializer: Some(Expression::new(
                ExpressionKind::IntLiteral(42),
                Span::new(0, 2),
            )),
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
        };

        let decl = Declaration::new(
            DeclarationKind::Variable(var),
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(decl.kind, DeclarationKind::Variable(_)));
    }

    // ============ TYPE VARIANTS ============

    #[test]
    fn test_type_primitives() {
        assert_eq!(AxleType::Void, AxleType::Void);
        assert_eq!(AxleType::Bool, AxleType::Bool);
        assert_eq!(AxleType::I32, AxleType::I32);
        assert_eq!(AxleType::F64, AxleType::F64);
        assert_eq!(AxleType::StringType, AxleType::StringType);
        assert_eq!(AxleType::Char, AxleType::Char);
    }

    #[test]
    fn test_type_array() {
        let array_type = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: Some(10),
        };

        assert!(matches!(array_type, AxleType::Array { .. }));
    }

    #[test]
    fn test_type_pointer() {
        let ptr_type = AxleType::Pointer(Box::new(AxleType::I32));
        assert!(matches!(ptr_type, AxleType::Pointer(_)));
    }

    #[test]
    fn test_type_nullable() {
        let nullable = AxleType::Nullable(Box::new(AxleType::StringType));
        assert!(matches!(nullable, AxleType::Nullable(_)));
    }

    #[test]
    fn test_type_named() {
        let named = AxleType::Named {
            name: "Point".to_string(),
            generic_args: vec![],
        };

        assert!(matches!(named, AxleType::Named { .. }));
    }

    #[test]
    fn test_type_function() {
        let func_type = AxleType::Function {
            params: vec![AxleType::I32, AxleType::I32],
            return_type: Box::new(AxleType::I32),
        };

        assert!(matches!(func_type, AxleType::Function { .. }));
    }

    // ============ CLONING AND COMPARISON ============

    #[test]
    fn test_clone_expression() {
        let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2));
        let cloned = expr.clone();

        assert_eq!(expr.span, cloned.span);
        assert!(matches!(cloned.kind, ExpressionKind::IntLiteral(42)));
    }

    #[test]
    fn test_clone_statement() {
        let stmt = Statement::new(StatementKind::Break, Span::new(0, 5));
        let cloned = stmt.clone();

        assert_eq!(stmt.span, cloned.span);
        assert!(matches!(cloned.kind, StatementKind::Break));
    }

    #[test]
    fn test_clone_declaration() {
        let var = VariableDecl {
            name: "x".to_string(),
            var_type: Some(AxleType::I32),
            mutability: Mutability::Mutable,
            initializer: None,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
        };

        let decl = Declaration::new(
            DeclarationKind::Variable(var),
            Span::new(0, 5),
            NodeId::new(0),
        );
        let cloned = decl.clone();

        assert_eq!(decl.span, cloned.span);
    }

    #[test]
    fn test_type_equality() {
        let type1 = AxleType::I32;
        let type2 = AxleType::I32;

        assert_eq!(type1, type2);
    }

    #[test]
    fn test_mutability_variants() {
        let mutable_mut = Mutability::Mutable;
        let const_mut = Mutability::Const;

        assert_eq!(mutable_mut, Mutability::Mutable);
        assert_eq!(const_mut, Mutability::Const);
        assert_ne!(mutable_mut, const_mut);
    }
}
