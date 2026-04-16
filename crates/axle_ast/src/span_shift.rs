//! Recursively shift all spans in an AST by a given offset.
//!
//! Used to merge multiple source files (main + imports) into a single Program
//! with collision-free spans by offsetting imported spans.

use crate::declaration::*;
use crate::expression::*;
use crate::pattern::ForPattern;
use crate::program::Program;
use crate::statement::*;

/// Shift all spans in a program by the given offset.
///
/// This recursively shifts every span in the AST, preserving synthetic/dummy spans.
/// Used to make all NodeKeys globally unique when merging type_maps from multiple files.
pub fn shift_program_spans(mut program: Program, offset: u32) -> Program {
    program.span = program.span.shift(offset);
    for decl in &mut program.declarations {
        shift_declaration(decl, offset);
    }
    program
}

fn shift_declaration(decl: &mut Declaration, offset: u32) {
    decl.span = decl.span.shift(offset);

    // Shift all annotation spans
    for ann in &mut decl.annotations {
        shift_annotation(ann, offset);
    }

    // Shift based on declaration kind
    match &mut decl.kind {
        DeclarationKind::Function(f) => shift_function_decl(f, offset),
        DeclarationKind::Variable(v) => shift_variable_decl(v, offset),
        DeclarationKind::Struct(s) => shift_struct_decl(s, offset),
        DeclarationKind::Class(c) => shift_class_decl(c, offset),
        DeclarationKind::Interface(i) => shift_interface_decl(i, offset),
        DeclarationKind::Enum(e) => shift_enum_decl(e, offset),
        DeclarationKind::TypeAlias(_) => {
            // TypeAlias has no spans to shift beyond the declaration span
        }
        DeclarationKind::Import(_) => {
            // Import declarations have no spans to shift beyond the declaration span
        }
        DeclarationKind::ExportList(_) => {
            // ExportList has no spans to shift beyond the declaration span
        }
        DeclarationKind::ImplBlock(i) => shift_impl_block_decl(i, offset),
    }
}

fn shift_annotation(ann: &mut Annotation, offset: u32) {
    ann.span = ann.span.shift(offset);
    for arg in &mut ann.args {
        match arg {
            AnnotationArg::Named { name: _, value } => shift_expression(value, offset),
            AnnotationArg::Positional(expr) => shift_expression(expr, offset),
        }
    }
}

fn shift_function_decl(func: &mut FunctionDecl, offset: u32) {
    for param in &mut func.params {
        shift_parameter(param, offset);
    }
    for generic in &mut func.generic_params {
        generic.span = generic.span.shift(offset);
    }
    shift_block(&mut func.body, offset);
}

fn shift_parameter(param: &mut Parameter, offset: u32) {
    param.span = param.span.shift(offset);
}

fn shift_variable_decl(var: &mut VariableDecl, offset: u32) {
    if let Some(init) = &mut var.initializer {
        shift_expression(init, offset);
    }
}

fn shift_struct_decl(s: &mut StructDecl, offset: u32) {
    for field in &mut s.fields {
        field.span = field.span.shift(offset);
    }
}

fn shift_class_decl(c: &mut ClassDecl, offset: u32) {
    for member in &mut c.members {
        shift_class_member(member, offset);
    }
}

fn shift_class_member(member: &mut ClassMember, offset: u32) {
    match member {
        ClassMember::Method(func) => shift_function_decl(func, offset),
        ClassMember::Constructor(ctor) => shift_constructor_decl(ctor, offset),
        ClassMember::Field(field) => {
            field.span = field.span.shift(offset);
        }
        ClassMember::Destructor(block) => shift_block(block, offset),
    }
}

fn shift_constructor_decl(ctor: &mut ConstructorDecl, offset: u32) {
    for param in &mut ctor.params {
        shift_parameter(param, offset);
    }
    if let Some(super_args) = &mut ctor.super_args {
        for arg in super_args {
            shift_expression(arg, offset);
        }
    }
    shift_block(&mut ctor.body, offset);
}

fn shift_interface_decl(i: &mut InterfaceDecl, offset: u32) {
    for method in &mut i.methods {
        shift_interface_method(method, offset);
    }
}

fn shift_interface_method(method: &mut InterfaceMethod, offset: u32) {
    method.span = method.span.shift(offset);
    for param in &mut method.params {
        shift_parameter(param, offset);
    }
}

fn shift_enum_decl(e: &mut EnumDecl, offset: u32) {
    for variant in &mut e.variants {
        variant.span = variant.span.shift(offset);
    }
}

fn shift_impl_block_decl(i: &mut ImplBlockDecl, offset: u32) {
    for method in &mut i.methods {
        shift_function_decl(method, offset);
    }
}

fn shift_block(block: &mut Block, offset: u32) {
    block.span = block.span.shift(offset);
    for stmt in &mut block.statements {
        shift_statement(stmt, offset);
    }
}

fn shift_statement(stmt: &mut Statement, offset: u32) {
    stmt.span = stmt.span.shift(offset);

    match &mut stmt.kind {
        StatementKind::Declaration(decl) => shift_declaration(decl, offset),
        StatementKind::VariableDecl(v) => shift_variable_decl(v, offset),
        StatementKind::Expression(e) => shift_expression(e, offset),
        StatementKind::Return(e) => {
            if let Some(expr) = e {
                shift_expression(expr, offset);
            }
        }
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            shift_expression(condition, offset);
            shift_block(then_block, offset);
            if let Some(else_b) = else_block {
                shift_block(else_b, offset);
            }
            if let Some(else_stmt) = else_if {
                shift_statement(else_stmt, offset);
            }
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(init_stmt) = init {
                shift_statement(init_stmt, offset);
            }
            if let Some(cond) = condition {
                shift_expression(cond, offset);
            }
            if let Some(upd) = update {
                shift_expression(upd, offset);
            }
            shift_block(body, offset);
        }
        StatementKind::ForOf {
            pattern,
            iterable,
            body,
        } => {
            shift_for_pattern(pattern, offset);
            shift_expression(iterable, offset);
            shift_block(body, offset);
        }
        StatementKind::ForIn {
            pattern,
            iterable,
            body,
        } => {
            shift_for_pattern(pattern, offset);
            shift_expression(iterable, offset);
            shift_block(body, offset);
        }
        StatementKind::While { condition, body } => {
            shift_expression(condition, offset);
            shift_block(body, offset);
        }
        StatementKind::DoWhile { body, condition } => {
            shift_block(body, offset);
            shift_expression(condition, offset);
        }
        StatementKind::Switch {
            value,
            cases,
            default,
        } => {
            shift_expression(value, offset);
            for case in cases {
                shift_switch_case(case, offset);
            }
            if let Some(def) = default {
                shift_block(def, offset);
            }
        }
        StatementKind::Break | StatementKind::Continue => {}
        StatementKind::Defer(stmt) => shift_statement(stmt, offset),
        StatementKind::Unset(_) => {}
        StatementKind::Free(expr) => shift_expression(expr, offset),
        StatementKind::Throw(expr) => shift_expression(expr, offset),
        StatementKind::SuperCall { args } => {
            for arg in args {
                shift_expression(arg, offset);
            }
        }
        StatementKind::TryCatch {
            try_block,
            catches,
        } => {
            shift_block(try_block, offset);
            for clause in catches {
                shift_catch_clause(clause, offset);
            }
        }
        StatementKind::TryResources { resources, body } => {
            for resource in resources {
                shift_resource_decl(resource, offset);
            }
            shift_block(body, offset);
        }
        StatementKind::Synchronized { lock, body } => {
            if let Some(lock_expr) = lock {
                shift_expression(lock_expr, offset);
            }
            shift_block(body, offset);
        }
        StatementKind::Block(block) => shift_block(block, offset),
    }
}

fn shift_for_pattern(pattern: &mut ForPattern, _offset: u32) {
    match pattern {
        ForPattern::Identifier(_) => {}
        ForPattern::Destructure(_) => {} // String identifiers have no spans
    }
}

fn shift_switch_case(case: &mut SwitchCase, offset: u32) {
    case.span = case.span.shift(offset);
    shift_expression(&mut case.value, offset);
    shift_block(&mut case.body, offset);
}

fn shift_match_arm(arm: &mut MatchArm, offset: u32) {
    arm.span = arm.span.shift(offset);
    shift_expression(&mut arm.body, offset);
    // arm.pattern: Pattern - may need span shifting if Pattern has spans
}

fn shift_catch_clause(clause: &mut CatchClause, offset: u32) {
    shift_block(&mut clause.body, offset);
}

fn shift_resource_decl(resource: &mut ResourceDecl, offset: u32) {
    shift_expression(&mut resource.initializer, offset);
}

fn shift_expression(expr: &mut Expression, offset: u32) {
    expr.span = expr.span.shift(offset);

    match &mut expr.kind {
        // Literals and simple expressions
        ExpressionKind::IntLiteral(_)
        | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::StringLiteral(_)
        | ExpressionKind::CharLiteral(_)
        | ExpressionKind::BoolLiteral(_)
        | ExpressionKind::NullLiteral
        | ExpressionKind::Identifier(_)
        | ExpressionKind::This
        | ExpressionKind::Error => {}

        ExpressionKind::StringInterpolation(parts) => {
            for part in parts {
                if let StringPart::Expression(e) = part {
                    shift_expression(e, offset);
                }
            }
        }

        ExpressionKind::Binary { left, op: _, right } => {
            shift_expression(left, offset);
            shift_expression(right, offset);
        }

        ExpressionKind::Unary { op: _, operand } => {
            shift_expression(operand, offset);
        }

        ExpressionKind::FieldAccess { object, field: _ } => {
            shift_expression(object, offset);
        }

        ExpressionKind::SafeFieldAccess { object, field: _ } => {
            shift_expression(object, offset);
        }

        ExpressionKind::IndexAccess { object, index } => {
            shift_expression(object, offset);
            shift_expression(index, offset);
        }

        ExpressionKind::ScopedPath {
            namespace,
            name: _,
        } => {
            shift_expression(namespace, offset);
        }

        ExpressionKind::FunctionCall {
            callee,
            args,
            generic_args: _,
        } => {
            shift_expression(callee, offset);
            for arg in args {
                shift_expression(arg, offset);
            }
        }

        ExpressionKind::MethodCall {
            object,
            method: _,
            args,
            generic_args: _,
        } => {
            shift_expression(object, offset);
            for arg in args {
                shift_expression(arg, offset);
            }
        }

        ExpressionKind::Malloc { target_type: _, count } => {
            shift_expression(count, offset);
        }

        ExpressionKind::New {
            class_name: _,
            args,
            generic_args: _,
        } => {
            for arg in args {
                shift_expression(arg, offset);
            }
        }

        ExpressionKind::ArenaAllocate {
            class_name: _,
            args,
            generic_args: _,
        } => {
            for arg in args {
                shift_expression(arg, offset);
            }
        }

        ExpressionKind::RefcountIncrement { object } => {
            shift_expression(object, offset);
        }

        ExpressionKind::RefcountDecrement { object } => {
            shift_expression(object, offset);
        }

        ExpressionKind::Spawn(e) => {
            shift_expression(e, offset);
        }

        ExpressionKind::AsyncBlock(block) => {
            shift_block(block, offset);
        }

        ExpressionKind::StructInit { name: _, fields } => {
            for field in fields {
                shift_expression(&mut field.value, offset);
            }
        }

        ExpressionKind::ArrayInit(elements) => {
            for elem in elements {
                shift_expression(elem, offset);
            }
        }

        ExpressionKind::TupleInit(elements) => {
            for elem in elements {
                shift_expression(elem, offset);
            }
        }

        ExpressionKind::TypeCheck { expr, check_type: _ } => {
            shift_expression(expr, offset);
        }

        ExpressionKind::TypeCheckNot { expr, check_type: _ } => {
            shift_expression(expr, offset);
        }

        ExpressionKind::Lambda {
            params,
            body,
            is_async: _,
        } => {
            for param in params {
                shift_lambda_param(param, offset);
            }
            shift_lambda_body(body, offset);
        }

        ExpressionKind::Match { value, arms } => {
            shift_expression(value, offset);
            for arm in arms {
                shift_match_arm(arm, offset);
            }
        }

        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            shift_expression(condition, offset);
            shift_expression(then_expr, offset);
            shift_expression(else_expr, offset);
        }

        ExpressionKind::Cast { expr, target_type: _ } => {
            shift_expression(expr, offset);
        }

        ExpressionKind::Dereference(e) => {
            shift_expression(e, offset);
        }

        ExpressionKind::AddressOf(e) => {
            shift_expression(e, offset);
        }

        ExpressionKind::Assignment { target, value } => {
            shift_expression(target, offset);
            shift_expression(value, offset);
        }

        ExpressionKind::CompoundAssignment {
            target,
            op: _,
            value,
        } => {
            shift_expression(target, offset);
            shift_expression(value, offset);
        }

        ExpressionKind::PreIncrement(e) | ExpressionKind::PreDecrement(e) => {
            shift_expression(e, offset);
        }

        ExpressionKind::PostIncrement(e) | ExpressionKind::PostDecrement(e) => {
            shift_expression(e, offset);
        }

        ExpressionKind::Await { future, timeout } => {
            shift_expression(future, offset);
            if let Some(t) = timeout {
                shift_expression(t, offset);
            }
        }
    }
}

fn shift_lambda_param(param: &mut LambdaParam, offset: u32) {
    // LambdaParam has no span field
}

fn shift_lambda_body(body: &mut LambdaBody, offset: u32) {
    match body {
        LambdaBody::Expression(e) => shift_expression(e, offset),
        LambdaBody::Block(b) => shift_block(b, offset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Span;

    #[test]
    fn test_shift_program_spans() {
        let decl = Declaration::new(
            DeclarationKind::Variable(VariableDecl {
                name: "x".to_string(),
                var_type: Some(crate::AxleType::I64),
                mutability: Mutability::Const,
                initializer: None,
                is_shared: false,
                is_atomic: false,
                is_volatile: false,
                span: Span::new(10, 20),
            }),
            Span::new(10, 20),
            axle_common::NodeId::new(1),
        );

        let program = Program::new(vec![decl], Span::new(0, 100));
        let shifted = shift_program_spans(program, 50);

        // Program span should shift
        assert_eq!(shifted.span.start, 50);
        assert_eq!(shifted.span.end, 150);

        // Declaration span should shift
        assert_eq!(shifted.declarations[0].span.start, 60);
        assert_eq!(shifted.declarations[0].span.end, 70);
    }

    #[test]
    fn test_shift_program_preserves_synthetic() {
        let decl = Declaration::new(
            DeclarationKind::Variable(VariableDecl {
                name: "x".to_string(),
                var_type: Some(crate::AxleType::I64),
                mutability: Mutability::Const,
                initializer: None,
                is_shared: false,
                is_atomic: false,
                is_volatile: false,
                span: Span::dummy(),
            }),
            Span::dummy(),
            axle_common::NodeId::new(2),
        );

        let program = Program::new(vec![decl], Span::new(0, 100));
        let shifted = shift_program_spans(program, 50);

        // Synthetic spans should remain synthetic
        assert!(shifted.declarations[0].span.is_synthetic());
    }
}
