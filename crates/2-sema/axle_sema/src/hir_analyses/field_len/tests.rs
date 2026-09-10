//! Unit coverage for the whole-program field-count scan.
//!
//! The tests build a one-class program by hand and read the stamp back off the
//! access, so each one pins a single disqualifier. The end-to-end shapes are in
//! `tests/samples/compile_pass/bounds/field_len_*.axle` (which must still trap)
//! and `optimize/field_len_*.axle` (the IR-text pair).

use axle_diagnostics::Span;
use axle_hir::{
    ArraySize, BoundsCheckPolicy, ClassFacts, FunctionId, HirAllocStrategy, HirAssignExpr,
    HirBlock, HirExpr, HirExprKind, HirField, HirFieldExpr, HirFunction, HirFunctionKind,
    HirIndexExpr, HirLValue, HirLenSource, HirMallocArray, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType, HirTypeDef, MallocRuntimeCheck, TypeId, Visibility,
};

use super::run;

const CLASS: TypeId = TypeId::new(0);

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn dyn_arr() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

/// `self.<index>` — a read of the class's array field.
fn field_read(index: u32) -> HirExpr {
    expr(
        dyn_arr(),
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
            index,
            origin: CLASS,
            load_attrs: Default::default(),
        }),
    )
}

/// `malloc<i32>(count)` with a literal count.
fn malloc(count: i128) -> HirExpr {
    expr(
        dyn_arr(),
        HirExprKind::MallocArray(HirMallocArray {
            elem: HirType::I32,
            count: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(count))),
            strategy: HirAllocStrategy::default(),
            runtime_check: MallocRuntimeCheck::default(),
            zero_data: false,
            supersedes: None,
        }),
    )
}

/// `self.<index> = value;`
fn store_field(index: u32, value: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
                    index,
                    origin: CLASS,
                },
                value: Box::new(value),
            }),
        )),
        Span::dummy(),
    )
}

/// `self.<index>[0];` as a statement, stamped `Header` the way lowering stamps
/// a dynamic-array receiver.
fn read_element(index: u32) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(field_read(index)),
                idx: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(0))),
                idx_signedness: Default::default(),
                check: BoundsCheckPolicy::Checked,
                len_source: HirLenSource::Header,
            }),
        )),
        Span::dummy(),
    )
}

/// A program holding one plain user class with one dynamic-array field, and
/// one function whose body is `stmts`.
fn program_with(stmts: Vec<HirStmt>) -> HirProgram {
    let mut p = HirProgram::default();
    p.push_type(HirTypeDef::Class {
        name: "Rows".to_string(),
        base: None,
        traits: Vec::new(),
        fields: vec![HirField {
            name: "data".to_string(),
            ty: dyn_arr(),
            span: Span::dummy(),
            visibility: Visibility::default(),
        }],
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        facts: ClassFacts::default(),
        span: Span::dummy(),
    });
    p.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "f".to_string(),
        kind: HirFunctionKind::Free,
        params: Vec::new(),
        return_type: HirType::Unit,
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    });
    p
}

/// The stamp on the `Index` node of the `k`-th statement.
fn stamp_of(p: &HirProgram, k: usize) -> HirLenSource {
    let f = p.functions.first().expect("the test program has one fn");
    let HirStmtKind::Expression(e) = &f.body.stmts[k].kind else {
        panic!("statement {k} is not an expression");
    };
    let HirExprKind::Index(i) = &e.kind else {
        panic!("statement {k} is not an index access");
    };
    i.len_source
}

#[test]
fn test_field_len_single_const_write_folds_the_count() {
    let mut p = program_with(vec![store_field(0, malloc(64)), read_element(0)]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Const(64));
}

#[test]
fn test_field_len_agreeing_writes_fold_the_shared_count() {
    let mut p = program_with(vec![
        store_field(0, malloc(64)),
        store_field(0, malloc(64)),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 2), HirLenSource::Const(64));
}

/// Two writes with different counts: neither is *the* length, and taking the
/// larger un-guards an overrun of the smaller buffer.
#[test]
fn test_field_len_disagreeing_writes_keep_the_header() {
    let mut p = program_with(vec![
        store_field(0, malloc(64)),
        store_field(0, malloc(2)),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 2), HirLenSource::Header);
}

/// A write whose value is not an allocation with a readable count — here a
/// bare local. An unknown length must disqualify, not be skipped over.
#[test]
fn test_field_len_unreadable_write_keeps_the_header() {
    let mut p = program_with(vec![
        store_field(0, malloc(64)),
        store_field(
            0,
            expr(dyn_arr(), HirExprKind::Local(axle_hir::LocalId::new(0))),
        ),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 2), HirLenSource::Header);
}

/// `&self.data` hands out a store channel this scan cannot follow.
#[test]
fn test_field_len_address_taken_field_keeps_the_header() {
    let mut p = program_with(vec![
        store_field(0, malloc(64)),
        HirStmt::new(
            HirStmtKind::Expression(expr(
                HirType::Ptr(None),
                HirExprKind::AddrOf(Box::new(field_read(0))),
            )),
            Span::dummy(),
        ),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 2), HirLenSource::Header);
}

/// A field nothing ever writes has no count to read — and no stamp to make.
#[test]
fn test_field_len_stdlib_build_keys_only_a_private_field() {
    // A stdlib module is compiled alone, so a `pub` field's writers are not
    // all in this program; the default visibility of the fixture is `Public`.
    let mut p = program_with(vec![store_field(0, malloc(64)), read_element(0)]);
    p.is_stdlib_build = true;
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Header);

    // A private field can be written only by the class's own methods, which
    // are in this module whatever build this is.
    let mut p = program_with(vec![store_field(0, malloc(64)), read_element(0)]);
    p.is_stdlib_build = true;
    if let HirTypeDef::Class { fields, .. } = p.type_def_mut(CLASS) {
        fields[0].visibility = Visibility::Private;
    }
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Const(64));
}

#[test]
fn test_field_len_never_written_field_keeps_the_header() {
    let mut p = program_with(vec![read_element(0)]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Header);
}

/// The pass only ever refines `Header`. An access already carrying a constant
/// keeps it, so a re-run cannot widen a length another pass narrowed.
#[test]
fn test_field_len_leaves_an_existing_const_stamp_alone() {
    let mut p = program_with(vec![store_field(0, malloc(64)), read_element(0)]);
    let f = p.functions.first_mut().expect("one fn");
    let HirStmtKind::Expression(e) = &mut f.body.stmts[1].kind else {
        panic!("expected an expression statement");
    };
    let HirExprKind::Index(i) = &mut e.kind else {
        panic!("expected an index access");
    };
    i.len_source = HirLenSource::Const(2);
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Const(2));
}

/// A count of zero is not a length worth folding: the field holds an empty
/// buffer and every access to it must trap, which the header already says.
#[test]
fn test_field_len_zero_count_keeps_the_header() {
    let mut p = program_with(vec![store_field(0, malloc(0)), read_element(0)]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Header);
}
