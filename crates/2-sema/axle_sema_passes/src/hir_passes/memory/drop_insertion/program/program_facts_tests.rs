//! Which types [`ProgramFacts`] lends a body as carrying a value teardown.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, HirFunctionKind, LocalRole};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirFieldExpr, HirLValue};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use super::ProgramFacts;
use crate::error::SemanticError;
use crate::hir_passes::drop_insertion::ProgramCallees;
use crate::hir_passes::synth_destructors::enum_teardown::tests::{
    destructor_binding_the_field, holder_of_an_owning_enum,
};

fn span() -> Span {
    Span::new(0, 1)
}

fn push_struct(program: &mut HirProgram, name: &str) -> TypeId {
    program.push_type(HirTypeDef::Struct {
        name: name.to_string(),
        fields: Vec::new(),
        traits: Vec::new(),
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
        name: format!("teardown_{of}"),
        kind: HirFunctionKind::Destructor {
            class: of,
            self_param: ParamId::new(0),
        },
        span: span(),
        ..Default::default()
    });
}

/// A program whose `Holder` has one field of an owning enum, a destructor
/// carrying the candidate teardown of it, a `grow` that stores `null` into the
/// field and, when `copied`, a `peek` that binds a copy of the field: the shape
/// the plan refutes.
fn program_with_candidate_teardown(copied: bool) -> HirProgram {
    let mut program = HirProgram::new();
    let (slot, holder) = holder_of_an_owning_enum(&mut program);
    program.push_function(destructor_binding_the_field(
        holder,
        slot,
        LocalRole::FieldReleaseCopy,
        true,
    ));
    let receiver = HirExpr::new(
        HirNodeId::new(0),
        span(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let store = HirExpr::new(
        HirNodeId::new(0),
        span(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(receiver.clone()),
                index: FieldIndex::new(0),
                origin: holder,
                bytes: AccessBytes::default(),
            },
            value: Box::new(HirExpr::new(
                HirNodeId::new(0),
                span(),
                HirType::User(slot),
                HirExprKind::NullLiteral,
            )),
        }),
    );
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
    program.push_function(function(
        "grow",
        vec![HirStmt::new(HirStmtKind::Expression(store), span())],
    ));
    if copied {
        let read = HirExpr::new(
            HirNodeId::new(0),
            span(),
            HirType::User(slot),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver),
                FieldIndex::new(0),
                holder,
            )),
        );
        let copy = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "copy".to_string(),
                ty: HirType::User(slot),
                init: Some(read),
                mutability: Mutability::Immutable,
            }),
            span(),
        );
        // The copy is read as a bare value, which lets the view leave the
        // function: the shape the plan must refuse a teardown under.
        let escape = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                span(),
                HirType::User(slot),
                HirExprKind::Local(LocalId::new(0)),
            )),
            span(),
        );
        program.push_function(function("peek", vec![copy, escape]));
    }
    program
}

fn settle(program: &mut HirProgram) -> Vec<SemanticError> {
    let mut errors = Vec::new();
    ProgramFacts::of(program).settle_enum_teardowns(program, &mut errors);
    errors
}

fn teardown_len(program: &HirProgram) -> usize {
    program.functions[0].body.stmts.len()
}

/// A destructor carrying a teardown for a field a copy now names loses it: the
/// candidate was written before the transforms, the plan is solved after them.
#[test]
fn test_program_facts_prunes_a_teardown_a_copy_now_aliases() {
    let mut program = program_with_candidate_teardown(true);
    assert!(settle(&mut program).is_empty());
    assert_eq!(teardown_len(&program), 0);
}

#[test]
fn test_program_facts_keeps_a_teardown_nothing_copies() {
    let mut program = program_with_candidate_teardown(false);
    assert!(settle(&mut program).is_empty());
    assert_eq!(teardown_len(&program), 2);
}

/// The plan proves the field sole-held and no destructor tears it down: the
/// payload would leak at teardown, which is refused as an internal error.
#[test]
fn test_program_facts_refuses_a_sole_held_field_nothing_tears_down() {
    let mut program = program_with_candidate_teardown(false);
    program.functions[0].body.stmts.clear();
    assert_eq!(settle(&mut program).len(), 1);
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

/// `pick` returns an element of the `own` array its teardown walks. The early
/// table cannot see that the element is taken out of the array and proves no
/// hand-over, where the walk's refined solve does (the sample balances its
/// allocations on that proof). The analysis passing is the refinement check
/// finding nothing the early table proved and the refined one lost.
#[test]
fn test_program_facts_early_table_proves_no_hand_over_of_a_taken_element() {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/samples/compile_pass/memory/own_array_param_returns_one_element.axle"
    ));
    let program = crate::tests::analyze_code(source).expect("the sample analyses");
    let pick = program
        .functions
        .iter()
        .find(|f| f.name == "pick")
        .expect("the sample declares `pick`")
        .id;
    let facts = ProgramFacts::of(&program);
    let early = ProgramCallees::solved_returns(&program, facts.string_facts.ownership());
    assert!(
        !early.function_hands_over(pick),
        "the early table proves less"
    );
}

/// A stdlib function whose result is one of its arguments, whole, mints no
/// handle, as one handing back a receiver field does not: both are left out of
/// what a handle-typed call result is acquired from.
#[test]
fn test_program_facts_a_returned_argument_is_no_minted_result() {
    const FLUENT: FunctionId = FunctionId::new(3);
    const FIELD_VIEW: FunctionId = FunctionId::new(4);
    let mut program = HirProgram::new();
    program.stdlib_returned_arguments.insert(FLUENT, 0);
    program.stdlib_opaque_returns.insert(FIELD_VIEW);
    let facts = ProgramFacts::of(&program);
    let unminted = facts
        .tables(&program.types, &program.stdlib_handle_teardowns)
        .unminted_returns
        .clone();
    assert_eq!(unminted, HashSet::from([FLUENT, FIELD_VIEW]));
}
