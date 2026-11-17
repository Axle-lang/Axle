//! Which types [`ProgramFacts`] lends a body as carrying a value teardown.

use std::collections::HashSet;

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, ArraySize, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirField, HirFieldExpr,
    HirFunction, HirFunctionKind, HirLValue, HirNodeId, HirParameter, HirProgram, HirStmt,
    HirStmtKind, HirType, HirTypeDef, HirVariableDecl, LocalId, ParamId, TypeId, Visibility,
};

use super::ProgramFacts;
use crate::error::SemanticError;

fn span() -> Span {
    Span::new(0, 1)
}

fn push_struct(program: &mut HirProgram, name: &str) -> TypeId {
    program.push_type(HirTypeDef::Struct {
        name: name.to_string(),
        fields: Vec::new(),
        implements: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: span(),
    })
}

fn push_class(program: &mut HirProgram, name: &str) -> TypeId {
    program.push_type(HirTypeDef::Class {
        name: name.to_string(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: span(),
        facts: Default::default(),
    })
}

fn push_destructor(program: &mut HirProgram, of: TypeId) {
    program.push_function(HirFunction {
        name: format!("teardown_{}", of.0),
        kind: HirFunctionKind::Destructor {
            class: of,
            self_param: ParamId::new(0),
        },
        span: span(),
        ..Default::default()
    });
}

/// A class whose one field is a dynamic array, stored fresh by `grow`, and
/// copied into a binding by `peek` when `copied`.
fn buffer_class_with_copy(program: &mut HirProgram, copied: bool) -> TypeId {
    let array = HirType::Array {
        size: ArraySize::Dynamic,
        elem: Box::new(HirType::I32),
    };
    let node = HirNodeId::new(0);
    let class = program.push_type(HirTypeDef::Class {
        name: "Buffer".to_string(),
        base: None,
        traits: Vec::new(),
        fields: vec![HirField {
            name: "data".to_string(),
            ty: array.clone(),
            span: span(),
            visibility: Visibility::Public,
        }],
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: span(),
        facts: Default::default(),
    });
    let receiver = || {
        HirExpr::new(
            node,
            span(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        )
    };
    let function = |name: &str, stmts: Vec<HirStmt>| HirFunction {
        name: name.to_string(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "self".to_string(),
            ty: HirType::I32,
            ..HirParameter::default()
        }],
        body: HirBlock::new(stmts, span()),
        span: span(),
        ..Default::default()
    };
    let store = HirExpr::new(
        node,
        span(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(receiver()),
                index: 0,
                origin: class,
                bytes: AccessBytes::default(),
            },
            value: Box::new(HirExpr::new(
                node,
                span(),
                array.clone(),
                HirExprKind::ArrayInit(Vec::new()),
            )),
        }),
    );
    program.push_function(function(
        "grow",
        vec![HirStmt::new(HirStmtKind::Expression(store), span())],
    ));
    if copied {
        let read = HirExpr::new(
            node,
            span(),
            array.clone(),
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver()), 0, class)),
        );
        let copy = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "copy".to_string(),
                ty: array,
                init: Some(read),
                mutability: Mutability::Immutable,
            }),
            span(),
        );
        program.push_function(function("peek", vec![copy]));
    }
    class
}

fn refused_releases(program: &HirProgram) -> Vec<SemanticError> {
    let mut errors = Vec::new();
    ProgramFacts::of(program).refuse_unproven_enum_releases(program, &mut errors);
    errors
}

/// A destructor that frees a field while a transform has left a copy of it is
/// refused: the proof it was admitted under no longer holds.
#[test]
fn test_program_facts_refuses_a_released_field_a_copy_now_aliases() {
    let mut program = HirProgram::new();
    let class = buffer_class_with_copy(&mut program, true);
    program.set_released_enum_fields(HashSet::from([(class, 0)]));
    assert_eq!(refused_releases(&program).len(), 1);
}

#[test]
fn test_program_facts_accepts_a_released_field_nothing_copies() {
    let mut program = HirProgram::new();
    let class = buffer_class_with_copy(&mut program, false);
    program.set_released_enum_fields(HashSet::from([(class, 0)]));
    assert!(refused_releases(&program).is_empty());
}

#[test]
fn test_program_facts_accepts_a_copied_field_no_destructor_releases() {
    let mut program = HirProgram::new();
    buffer_class_with_copy(&mut program, true);
    assert!(refused_releases(&program).is_empty());
}

fn value_destructors(program: &HirProgram) -> HashSet<TypeId> {
    let facts = ProgramFacts::of(program);
    facts
        .tables(&program.types, &program.stdlib_handle_teardowns)
        .value_destructors
        .clone()
}

#[test]
fn test_program_facts_struct_with_destructor_carries_a_value_teardown() {
    let mut program = HirProgram::new();
    let torn_down = push_struct(&mut program, "Buffer");
    push_destructor(&mut program, torn_down);
    assert_eq!(value_destructors(&program), HashSet::from([torn_down]));
}

#[test]
fn test_program_facts_struct_without_destructor_carries_no_value_teardown() {
    let mut program = HirProgram::new();
    push_struct(&mut program, "Point");
    assert!(value_destructors(&program).is_empty());
}

/// A class local holds a pointer, not the storage: its teardown is the heap
/// object's, never a value teardown.
#[test]
fn test_program_facts_class_with_destructor_carries_no_value_teardown() {
    let mut program = HirProgram::new();
    let class = push_class(&mut program, "Node");
    push_destructor(&mut program, class);
    assert!(value_destructors(&program).is_empty());
}

#[test]
fn test_program_facts_value_teardowns_name_only_the_torn_down_structs() {
    let mut program = HirProgram::new();
    let plain = push_struct(&mut program, "Point");
    let torn_down = push_struct(&mut program, "Buffer");
    let class = push_class(&mut program, "Node");
    push_destructor(&mut program, torn_down);
    push_destructor(&mut program, class);
    let teardowns = value_destructors(&program);
    assert!(teardowns.contains(&torn_down));
    assert!(!teardowns.contains(&plain));
    assert!(!teardowns.contains(&class));
}
