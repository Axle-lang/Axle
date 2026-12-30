//! Tests of the read-only refinement over hand-built bodies: one positive per way
//! a struct is only read, and one refusal per gate.
//!
//! Hand-built HIR proves the gates agree with their own model; the front-end
//! counterpart over real source is the sibling source_tests module.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::{AccessBytes, HirFunctionKind};

use axle_hir::expr::{
    Capture, CaptureMode, CaptureSource, EnvTier, HirAssignExpr, HirCallExpr, HirCallTarget,
    HirClosure, HirExpr, HirExprKind, HirFieldExpr, HirLValue,
};
use axle_hir::program::HirField;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_sema_decisions::recorder;

use super::*;

/// Scalar fields of the wide struct: past [`LEND_MIN_SCALARS`].
const WIDE_FIELDS: usize = 8;

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn int(value: i128) -> HirExpr {
    expr(HirType::I32, HirExprKind::IntLiteral(value))
}

fn stmt(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
}

fn ret(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(Some(e)), Span::dummy())
}

/// The parameter `p0` of struct type `ty`, as a value.
fn param_use(ty: TypeId) -> HirExpr {
    expr(
        HirType::User(ty),
        HirExprKind::Param(ParamId::new(PARAM_ZERO)),
    )
}

/// The id every fixture function gives its one parameter.
const PARAM_ZERO: u32 = 0;

/// `p0.f0`.
fn field_read(ty: TypeId) -> HirExpr {
    expr(
        HirType::I32,
        HirExprKind::Field(HirFieldExpr::new(
            Box::new(param_use(ty)),
            FieldIndex::new(0),
            ty,
        )),
    )
}

/// `p0.f0 = 1;`
fn field_store(ty: TypeId) -> HirStmt {
    let target = HirLValue::Field {
        receiver: Box::new(param_use(ty)),
        index: FieldIndex::new(0),
        origin: ty,
        bytes: AccessBytes::default(),
    };
    stmt(expr(
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(int(1)),
        }),
    ))
}

/// `p0 = p0;`
fn rebind(ty: TypeId) -> HirStmt {
    stmt(expr(
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(PARAM_ZERO)),
            value: Box::new(param_use(ty)),
        }),
    ))
}

/// `&p0;`
fn address_of(ty: TypeId) -> HirStmt {
    let pointer = HirType::HeapOwned(Box::new(HirType::User(ty)));
    stmt(expr(pointer, HirExprKind::AddrOf(Box::new(param_use(ty)))))
}

/// A closure value capturing `p0`.
fn closure_capturing(ty: TypeId) -> HirStmt {
    stmt(expr(
        HirType::Unit,
        HirExprKind::Closure(HirClosure {
            fid: FunctionId::new(1),
            captures: vec![Capture {
                source: CaptureSource::Param(ParamId::new(PARAM_ZERO)),
                ty: HirType::User(ty),
                mode: CaptureMode::ByValueCopy,
                refcount_on_capture: false,
                nullability: Default::default(),
            }],
            env_tier: EnvTier::Stack,
            escape: Default::default(),
        }),
    ))
}

/// `f0(p0);` — a call to the first function of the program.
fn call_first(ty: TypeId) -> HirStmt {
    stmt(expr(
        HirType::I32,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![param_use(ty)],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    ))
}

fn struct_of(name: &str, fields: usize) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.into(),
        fields: (0..fields)
            .map(|i| HirField {
                name: format!("f{i}"),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            })
            .collect(),
        traits: vec![],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
    }
}

/// A program holding a wide and a narrow struct, to which functions are added.
struct Fixture {
    program: HirProgram,
    wide: TypeId,
    narrow: TypeId,
}

impl Fixture {
    fn new() -> Self {
        let mut program = HirProgram::new();
        let wide = program.add_type(struct_of("Wide", WIDE_FIELDS));
        let narrow = program.add_type(struct_of("Narrow", 1));
        Self {
            program,
            wide,
            narrow,
        }
    }

    /// A function of one struct parameter `p0` with `body`.
    fn function(ty: TypeId, ownership: OwnershipKind, body: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(PARAM_ZERO),
                name: "p0".into(),
                ty: HirType::User(ty),
                ownership,
                ..Default::default()
            }],
            return_type: HirType::I32,
            body: HirBlock::new(body, Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn add(&mut self, f: HirFunction) -> FunctionId {
        self.program.push_function(f)
    }

    /// The passing of each parameter of function `id` after the pass runs.
    fn passing_of(&mut self, id: FunctionId, launched: &HashSet<FunctionId>) -> Vec<ParamPassing> {
        run(&mut self.program, launched);
        let f = self
            .program
            .try_function(id)
            .expect("the function was added");
        f.params.iter().map(|p| p.passing).collect()
    }

    /// The passing of the only parameter of a lone wide-struct function.
    fn lone(body: impl FnOnce(TypeId) -> Vec<HirStmt>) -> ParamPassing {
        let mut fixture = Fixture::new();
        let stmts = body(fixture.wide);
        let id = fixture.add(Fixture::function(
            fixture.wide,
            OwnershipKind::Borrowed,
            stmts,
        ));
        fixture.passing_of(id, &HashSet::new())[0]
    }
}

/// The wide struct inside `levels` single-field wrappers; the outermost's id.
fn wrapped_wide(fixture: &mut Fixture, levels: usize) -> TypeId {
    let mut ty = fixture.wide;
    for level in 0..levels {
        let mut def = struct_of(&format!("Wrap{level}"), 1);
        if let HirTypeDef::Struct { fields, .. } = &mut def {
            for field in fields.iter_mut() {
                field.ty = HirType::User(ty);
            }
        }
        ty = fixture.program.add_type(def);
    }
    ty
}

/// Wrappers a struct is counted through, below the cap.
const SHALLOW_WRAPPERS: usize = 1;

/// A struct nested past the counting cap is left uncounted, and an uncounted
/// struct keeps the by-value convention.
#[test]
fn test_run_nesting_past_the_cap_keeps_the_by_value_convention() {
    let mut fixture = Fixture::new();
    let outer = wrapped_wide(&mut fixture, NESTING_DEPTH_CAP + 2);
    let id = fixture.add(Fixture::function(
        outer,
        OwnershipKind::Borrowed,
        vec![ret(field_read(outer))],
    ));
    assert_eq!(
        fixture.passing_of(id, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

/// The control: the same wide struct, nested within the cap, is counted and lent.
#[test]
fn test_run_nesting_within_the_cap_is_counted_and_lent() {
    let mut fixture = Fixture::new();
    let outer = wrapped_wide(&mut fixture, SHALLOW_WRAPPERS);
    let id = fixture.add(Fixture::function(
        outer,
        OwnershipKind::Borrowed,
        vec![ret(field_read(outer))],
    ));
    assert_eq!(
        fixture.passing_of(id, &HashSet::new()),
        [ParamPassing::ByReadOnlyAddress]
    );
}

#[test]
fn test_run_struct_read_through_fields_is_lent() {
    let passing = Fixture::lone(|ty| vec![ret(field_read(ty))]);
    assert_eq!(passing, ParamPassing::ByReadOnlyAddress);
}

#[test]
fn test_run_whole_value_read_is_lent() {
    let passing = Fixture::lone(|ty| vec![ret(param_use(ty))]);
    assert_eq!(passing, ParamPassing::ByReadOnlyAddress);
}

#[test]
fn test_run_field_store_is_refused() {
    let passing = Fixture::lone(|ty| vec![field_store(ty), ret(field_read(ty))]);
    assert_eq!(passing, ParamPassing::ByValue);
}

#[test]
fn test_run_whole_value_rebind_is_refused() {
    let passing = Fixture::lone(|ty| vec![rebind(ty), ret(field_read(ty))]);
    assert_eq!(passing, ParamPassing::ByValue);
}

#[test]
fn test_run_address_taken_is_refused() {
    let passing = Fixture::lone(|ty| vec![address_of(ty), ret(field_read(ty))]);
    assert_eq!(passing, ParamPassing::ByValue);
}

#[test]
fn test_run_parameter_captured_by_a_closure_is_refused() {
    let passing = Fixture::lone(|ty| vec![closure_capturing(ty), ret(field_read(ty))]);
    assert_eq!(passing, ParamPassing::ByValue);
}

#[test]
fn test_run_self_calling_function_is_refused() {
    let passing = Fixture::lone(|ty| vec![call_first(ty), ret(field_read(ty))]);
    assert_eq!(passing, ParamPassing::ByValue);
}

#[test]
fn test_run_function_used_as_a_value_is_refused() {
    let mut fixture = Fixture::new();
    let wide = fixture.wide;
    let reader = fixture.add(Fixture::function(
        wide,
        OwnershipKind::Borrowed,
        vec![ret(field_read(wide))],
    ));
    let names_it = Fixture::function(
        wide,
        OwnershipKind::Borrowed,
        vec![stmt(expr(HirType::I32, HirExprKind::FnValue(reader)))],
    );
    fixture.add(names_it);
    assert_eq!(
        fixture.passing_of(reader, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

#[test]
fn test_run_launched_function_is_refused() {
    let mut fixture = Fixture::new();
    let wide = fixture.wide;
    let task = fixture.add(Fixture::function(
        wide,
        OwnershipKind::Borrowed,
        vec![ret(field_read(wide))],
    ));
    let launched = HashSet::from([task]);
    assert_eq!(fixture.passing_of(task, &launched), [ParamPassing::ByValue]);
}

#[test]
fn test_run_function_a_trait_slot_can_select_is_refused() {
    let mut fixture = Fixture::new();
    let wide = fixture.wide;
    let body = fixture.add(Fixture::function(
        wide,
        OwnershipKind::Borrowed,
        vec![ret(field_read(wide))],
    ));
    let mut declarer = struct_of("Declarer", 1);
    if let HirTypeDef::Struct {
        traits, methods, ..
    } = &mut declarer
    {
        traits.push(wide);
        methods.push(body);
    }
    fixture.program.add_type(declarer);
    assert_eq!(
        fixture.passing_of(body, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

#[test]
fn test_run_constructor_is_refused() {
    let mut fixture = Fixture::new();
    let wide = fixture.wide;
    let mut constructor =
        Fixture::function(wide, OwnershipKind::Borrowed, vec![ret(field_read(wide))]);
    constructor.kind = HirFunctionKind::Constructor {
        class: wide,
        self_param: ParamId::new(PARAM_ZERO + 1),
    };
    let id = fixture.add(constructor);
    assert_eq!(
        fixture.passing_of(id, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

#[test]
fn test_run_owned_parameter_is_refused() {
    let mut fixture = Fixture::new();
    let wide = fixture.wide;
    let id = fixture.add(Fixture::function(
        wide,
        OwnershipKind::Owned,
        vec![ret(field_read(wide))],
    ));
    assert_eq!(
        fixture.passing_of(id, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

#[test]
fn test_run_struct_narrow_enough_for_registers_stays_by_value() {
    let mut fixture = Fixture::new();
    let narrow = fixture.narrow;
    let id = fixture.add(Fixture::function(
        narrow,
        OwnershipKind::Borrowed,
        vec![ret(field_read(narrow))],
    ));
    assert_eq!(
        fixture.passing_of(id, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

#[test]
fn test_run_class_typed_parameter_is_not_a_struct() {
    let mut fixture = Fixture::new();
    let wide = fixture.wide;
    let mut class_param = Fixture::function(wide, OwnershipKind::Borrowed, vec![]);
    class_param.params[0].ty = HirType::HeapOwned(Box::new(HirType::User(wide)));
    let id = fixture.add(class_param);
    assert_eq!(
        fixture.passing_of(id, &HashSet::new()),
        [ParamPassing::ByValue]
    );
}

#[test]
fn test_run_journal_files_the_refusal_under_its_premise() {
    let log = recorder().expect("a fresh thread is not recording");
    let stored = Fixture::lone(|ty| vec![field_store(ty), ret(field_read(ty))]);
    assert_eq!(stored, ParamPassing::ByValue);
    let lent = Fixture::lone(|ty| vec![ret(field_read(ty))]);
    assert_eq!(lent, ParamPassing::ByReadOnlyAddress);

    let decisions = log.take();
    let outcomes: Vec<Outcome> = decisions.iter().map(|d| d.outcome).collect();
    assert_eq!(
        outcomes,
        [
            Outcome::Declined(Blocker::ParameterWrittenInBody),
            Outcome::Applied(Reason::NoWriteThroughAndNoEscape),
        ]
    );
    assert!(
        decisions[0].detail.contains("`p0`"),
        "the line names the parameter: {}",
        decisions[0].detail
    );
}
