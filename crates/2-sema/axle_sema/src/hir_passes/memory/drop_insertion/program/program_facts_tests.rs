//! Which types [`ProgramFacts`] lends a body as carrying a value teardown.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{HirFunction, HirFunctionKind, HirProgram, HirTypeDef, ParamId, TypeId};

use super::ProgramFacts;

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
