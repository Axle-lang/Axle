use crate::declaration::{
    Annotation, ClassDecl, ClassMember, Declaration, DeclarationKind, EnumDecl, FunctionDecl,
    InterfaceDecl, Program, StructDecl,
};
use crate::expression::{Expression, ExpressionKind, LambdaBody, StringPart};
use crate::pattern::Pattern;
use crate::statement::{Block, Statement, StatementKind};
use crate::types::AxleType;

/// Trait for traversing the AST without modifying it.
/// Implemented by each compiler pass (type-checker, safety analysis, codegen).
pub trait AstVisitor {
    fn visit_program(&mut self, program: &Program);
    fn visit_declaration(&mut self, decl: &Declaration);
    fn visit_function(&mut self, func: &FunctionDecl);
    fn visit_class(&mut self, class: &ClassDecl);
    fn visit_struct(&mut self, strct: &StructDecl);
    fn visit_interface(&mut self, iface: &InterfaceDecl);
    fn visit_enum(&mut self, _enum_decl: &EnumDecl) {}
    fn visit_statement(&mut self, stmt: &Statement);
    fn visit_expression(&mut self, expr: &Expression);
    fn visit_type(&mut self, ty: &AxleType);
    fn visit_block(&mut self, block: &Block);
    fn visit_pattern(&mut self, _pattern: &Pattern) {}
    fn visit_annotation(&mut self, _annotation: &Annotation) {}
}

/// Default visitor implementation that traverses recursively.
/// Concrete implementations override only methods they care about.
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
        _ => {}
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

pub fn walk_block(visitor: &mut dyn AstVisitor, block: &Block) {
    visitor.visit_block(block);
    for stmt in &block.statements {
        walk_statement(visitor, stmt);
    }
}

pub fn walk_statement(visitor: &mut dyn AstVisitor, stmt: &Statement) {
    visitor.visit_statement(stmt);
    match &stmt.kind {
        StatementKind::VariableDecl(var) => {
            if let Some(ty) = &var.var_type {
                walk_type(visitor, ty);
            }
            if let Some(init) = &var.initializer {
                walk_expression(visitor, init);
            }
        }
        StatementKind::Expression(expr) => {
            walk_expression(visitor, expr);
        }
        StatementKind::Return(Some(expr)) => {
            walk_expression(visitor, expr);
        }
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            walk_expression(visitor, condition);
            walk_block(visitor, then_block);
            if let Some(else_blk) = else_block {
                walk_block(visitor, else_blk);
            }
            if let Some(else_if_stmt) = else_if {
                walk_statement(visitor, else_if_stmt);
            }
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(init_stmt) = init {
                walk_statement(visitor, init_stmt);
            }
            if let Some(cond) = condition {
                walk_expression(visitor, cond);
            }
            if let Some(upd) = update {
                walk_expression(visitor, upd);
            }
            walk_block(visitor, body);
        }
        StatementKind::ForOf { iterable, body, .. } => {
            walk_expression(visitor, iterable);
            walk_block(visitor, body);
        }
        StatementKind::ForIn { iterable, body, .. } => {
            walk_expression(visitor, iterable);
            walk_block(visitor, body);
        }
        StatementKind::While { condition, body } => {
            walk_expression(visitor, condition);
            walk_block(visitor, body);
        }
        StatementKind::DoWhile { body, condition } => {
            walk_block(visitor, body);
            walk_expression(visitor, condition);
        }
        StatementKind::Switch {
            value,
            cases,
            default,
        } => {
            walk_expression(visitor, value);
            for case in cases {
                walk_expression(visitor, &case.value);
                walk_block(visitor, &case.body);
            }
            if let Some(default_block) = default {
                walk_block(visitor, default_block);
            }
        }
        StatementKind::Match { value, arms } => {
            walk_expression(visitor, value);
            for arm in arms {
                walk_pattern(visitor, &arm.pattern);
                walk_expression(visitor, &arm.body);
            }
        }
        StatementKind::Defer(deferred) => {
            walk_statement(visitor, deferred);
        }
        StatementKind::Free(expr) => {
            walk_expression(visitor, expr);
        }
        StatementKind::Throw(expr) => {
            walk_expression(visitor, expr);
        }
        StatementKind::TryCatch { try_block, catches } => {
            walk_block(visitor, try_block);
            for catch in catches {
                walk_block(visitor, &catch.body);
            }
        }
        StatementKind::TryResources { resources, body } => {
            for resource in resources {
                walk_type(visitor, &resource.resource_type);
                walk_expression(visitor, &resource.initializer);
            }
            walk_block(visitor, body);
        }
        StatementKind::Synchronized { lock, body } => {
            if let Some(lock_expr) = lock {
                walk_expression(visitor, lock_expr);
            }
            walk_block(visitor, body);
        }
        StatementKind::Declaration(decl) => {
            walk_declaration(visitor, decl);
        }
        StatementKind::SuperCall { args } => {
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        StatementKind::Block(block) => {
            walk_block(visitor, block);
        }
        _ => {}
    }
}

pub fn walk_pattern(visitor: &mut dyn AstVisitor, pattern: &Pattern) {
    visitor.visit_pattern(pattern);
    match pattern {
        Pattern::Variant {
            name: _,
            bindings: _,
        } => {}
        Pattern::Literal(expr) => {
            walk_expression(visitor, expr);
        }
        Pattern::Binding(_) | Pattern::Wildcard => {}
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

pub fn walk_expression(visitor: &mut dyn AstVisitor, expr: &Expression) {
    visitor.visit_expression(expr);
    match &expr.kind {
        ExpressionKind::Binary { left, right, .. } => {
            walk_expression(visitor, left);
            walk_expression(visitor, right);
        }
        ExpressionKind::Unary { operand, .. } => {
            walk_expression(visitor, operand);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => {
            walk_expression(visitor, object);
        }
        ExpressionKind::IndexAccess { object, index } => {
            walk_expression(visitor, object);
            walk_expression(visitor, index);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            walk_expression(visitor, callee);
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            walk_expression(visitor, object);
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::Malloc { target_type, count } => {
            walk_type(visitor, target_type);
            walk_expression(visitor, count);
        }
        ExpressionKind::New { args, .. } => {
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::Spawn(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::StructInit { fields, .. } => {
            for field in fields {
                walk_expression(visitor, &field.value);
            }
        }
        ExpressionKind::ArrayInit(exprs) => {
            for expr in exprs {
                walk_expression(visitor, expr);
            }
        }
        ExpressionKind::TupleInit(exprs) => {
            for expr in exprs {
                walk_expression(visitor, expr);
            }
        }
        ExpressionKind::AddressOf(expr) | ExpressionKind::Dereference(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::Cast { expr, target_type } => {
            walk_expression(visitor, expr);
            walk_type(visitor, target_type);
        }
        ExpressionKind::TypeCheck { expr, check_type }
        | ExpressionKind::TypeCheckNot { expr, check_type } => {
            walk_expression(visitor, expr);
            walk_type(visitor, check_type);
        }
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            walk_expression(visitor, condition);
            walk_expression(visitor, then_expr);
            walk_expression(visitor, else_expr);
        }
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            walk_expression(visitor, target);
            walk_expression(visitor, value);
        }
        ExpressionKind::PostIncrement(expr)
        | ExpressionKind::PostDecrement(expr)
        | ExpressionKind::PreIncrement(expr)
        | ExpressionKind::PreDecrement(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::Await { future, timeout } => {
            walk_expression(visitor, future);
            if let Some(t) = timeout {
                walk_expression(visitor, t);
            }
        }
        ExpressionKind::StringInterpolation(parts) => {
            for part in parts {
                if let StringPart::Expression(expr) = part {
                    walk_expression(visitor, expr);
                }
            }
        }
        ExpressionKind::ScopedPath { namespace, name: _ } => {
            walk_expression(visitor, namespace);
        }
        ExpressionKind::AsyncBlock(block) => {
            walk_block(visitor, block);
        }
        ExpressionKind::Lambda {
            params: _,
            body,
            is_async: _,
        } => match body {
            LambdaBody::Expression(expr) => walk_expression(visitor, expr),
            LambdaBody::Block(block) => walk_block(visitor, block),
        },
        ExpressionKind::Match { value, arms } => {
            walk_expression(visitor, value);
            for arm in arms {
                walk_pattern(visitor, &arm.pattern);
                walk_expression(visitor, &arm.body);
            }
        }
        _ => {}
    }
}

pub fn walk_type(visitor: &mut dyn AstVisitor, ty: &AxleType) {
    visitor.visit_type(ty);
    match ty {
        AxleType::Pointer(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Array { element_type, .. } => {
            walk_type(visitor, element_type);
        }
        AxleType::Nullable(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Tuple(types) => {
            for ty in types {
                walk_type(visitor, ty);
            }
        }
        AxleType::Named { generic_args, .. } => {
            for arg in generic_args {
                walk_type(visitor, arg);
            }
        }
        AxleType::Future(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Function {
            params,
            return_type,
        } => {
            for param in params {
                walk_type(visitor, param);
            }
            walk_type(visitor, return_type);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::declaration::{Declaration, DeclarationKind, FunctionDecl};
    use crate::node_id::NodeId;
    use crate::span::Span;
    use crate::statement::Block;

    struct CountingVisitor {
        declaration_count: usize,
        function_count: usize,
        type_count: usize,
    }

    impl AstVisitor for CountingVisitor {
        fn visit_program(&mut self, _: &Program) {}
        fn visit_declaration(&mut self, _: &Declaration) {
            self.declaration_count += 1;
        }
        fn visit_function(&mut self, _: &FunctionDecl) {
            self.function_count += 1;
        }
        fn visit_class(&mut self, _: &ClassDecl) {}
        fn visit_struct(&mut self, _: &StructDecl) {}
        fn visit_interface(&mut self, _: &InterfaceDecl) {}
        fn visit_statement(&mut self, _: &Statement) {}
        fn visit_expression(&mut self, _: &Expression) {}
        fn visit_type(&mut self, _: &AxleType) {
            self.type_count += 1;
        }
        fn visit_block(&mut self, _: &Block) {}
    }

    #[test]
    fn test_walk_empty_program() {
        let program = Program::empty(Span::new(0, 0));
        let mut visitor = CountingVisitor {
            declaration_count: 0,
            function_count: 0,
            type_count: 0,
        };
        walk_program(&mut visitor, &program);
        assert_eq!(visitor.declaration_count, 0);
    }

    #[test]
    fn test_walk_program_with_function() {
        let func = FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 0)),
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
        let program = Program::new(vec![decl], Span::new(0, 10));
        let mut visitor = CountingVisitor {
            declaration_count: 0,
            function_count: 0,
            type_count: 0,
        };
        walk_program(&mut visitor, &program);
        assert_eq!(visitor.declaration_count, 1);
        assert_eq!(visitor.function_count, 1);
        assert!(visitor.type_count > 0); // Void type
    }
}
