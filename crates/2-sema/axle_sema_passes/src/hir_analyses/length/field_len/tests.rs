//! Unit coverage for the whole-program field-count scan.
//!
//! The tests build a one-class program by hand and read the stamp back off the
//! access, so each one pins a single disqualifier. The end-to-end shapes are in
//! `tests/samples/compile_pass/bounds/field_len_*.axle` (which must still trap)
//! and `optimize/field_len_*.axle` (the IR-text pair).

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ops::{ArithOp, BitOp};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    AccessBytes, BoundsCheckPolicy, HirAllocStrategy, HirFunctionKind, HirLenSource,
};

use axle_hir::expr::{
    HirAllocation, HirArithBinary, HirAssignExpr, HirBitBinary, HirExpr, HirExprKind, HirFieldExpr,
    HirIndexExpr, HirLValue, HirNewArray,
};
use axle_hir::program::{
    ClassFacts, HirConstValue, HirField, HirFunction, HirGlobal, HirParameter, HirProgram,
    HirTypeDef,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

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
            index: FieldIndex::new(index),
            origin: CLASS,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    )
}

/// `new i32[count]`.
fn new_array_expr(count: Box<HirExpr>) -> HirExpr {
    expr(
        dyn_arr(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count,
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: Default::default(),
        }),
    )
}

/// `new i32[count]` with a literal count.
fn malloc(count: i128) -> HirExpr {
    new_array_expr(Box::new(expr(HirType::I64, HirExprKind::IntLiteral(count))))
}

/// `lhs <op> rhs` at type `ty`.
fn arith(ty: HirType, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        ty.clone(),
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: ty,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }),
    )
}

/// `new i32[count]` for a count the test builds itself.
fn new_array_of(count: HirExpr) -> HirExpr {
    new_array_expr(Box::new(count))
}

/// An `i32` literal.
fn int_literal(n: i128) -> HirExpr {
    expr(HirType::I32, HirExprKind::IntLiteral(n))
}

/// `lhs <op> rhs` on bits, at type `ty`.
fn bit(ty: HirType, op: BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        ty.clone(),
        HirExprKind::BitBinary(HirBitBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            signedness: Default::default(),
        }),
    )
}

/// A top-level `const <name> : i32 = <value>`, returned as its read.
fn const_global(p: &mut HirProgram, name: &str, value: i128) -> HirExpr {
    let id = p.push_global(HirGlobal {
        id: Default::default(),
        name: name.to_string(),
        ty: HirType::I32,
        init: HirConstValue::Int(value),
        span: Span::dummy(),
    });
    expr(HirType::I32, HirExprKind::Global(id))
}

/// `self.<index> = value;`
fn store_field(index: u32, value: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
                    index: FieldIndex::new(index),
                    origin: CLASS,
                    bytes: AccessBytes::default(),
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
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Header,
                bytes: AccessBytes::default(),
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
        store_field(0, expr(dyn_arr(), HirExprKind::Local(LocalId::new(0)))),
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

/// A count spelled as a product of two named constants — `new T[A * B]`,
/// the shape every capacity in the corpus takes. Folding it is what removes the
/// header load and the guard from each of the buffer's accesses.
#[test]
fn test_field_len_count_over_const_globals_folds_the_product() {
    let block_values = HirType::I32;
    let mut p = program_with(Vec::new());
    let a = const_global(&mut p, "BLOCK_VALUES", 64);
    let b = const_global(&mut p, "BATCH_LANES", 16);
    let count = arith(block_values, ArithOp::Mul, a, b);
    p.functions
        .first_mut()
        .expect("one fn")
        .body
        .stmts
        .extend([store_field(0, new_array_of(count)), read_element(0)]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Const(1024));
}

/// The same capacity written `2 * TABLE_SPAN`, which lowering strength-reduces
/// to a shift — the spelling every symbol-table field in the corpus carries, so
/// an `ArithBinary`-only fold would miss all of them.
#[test]
fn test_field_len_count_over_a_reduced_shift_folds_the_capacity() {
    let mut p = program_with(Vec::new());
    let span = const_global(&mut p, "TABLE_SPAN", 256);
    let count = bit(HirType::I32, BitOp::Shl, span, int_literal(1));
    p.functions
        .first_mut()
        .expect("one fn")
        .body
        .stmts
        .extend([store_field(0, new_array_of(count)), read_element(0)]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Const(512));
}

/// The same product one step past what an `i32` holds: the register wraps, so
/// the buffer really is that many elements and the unwrapped product names one
/// it is not. Refusing is the only sound answer — a count is never merely
/// bounded.
#[test]
fn test_field_len_wrapping_const_product_keeps_the_header() {
    let mut p = program_with(Vec::new());
    let a = const_global(&mut p, "A", 1 << 20);
    let b = const_global(&mut p, "B", 1 << 20);
    let count = arith(HirType::I32, ArithOp::Mul, a, b);
    p.functions
        .first_mut()
        .expect("one fn")
        .body
        .stmts
        .extend([store_field(0, new_array_of(count)), read_element(0)]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 1), HirLenSource::Header);
}

/// `param(<id>)` — a read of a constructor / method parameter.
fn param_read(id: u32) -> HirExpr {
    expr(HirType::I32, HirExprKind::Param(ParamId::new(id)))
}

/// `new Rows(args)` as sema lowers it — the construction node itself.
fn construction(args: Vec<HirExpr>) -> HirExpr {
    expr(
        HirType::HeapOwned(Box::new(HirType::User(CLASS))),
        HirExprKind::HeapAlloc(HirAllocation {
            ty: CLASS,
            args,
            strategy: HirAllocStrategy::default(),
            ctor: Default::default(),
            ctor_fid: None,
            escape: Default::default(),
            unwind: Default::default(),
        }),
    )
}

/// A free function whose body holds one construction of `CLASS`.
fn site_function(name: &str, args: Vec<HirExpr>) -> HirFunction {
    HirFunction {
        name: name.to_string(),
        kind: HirFunctionKind::Free,
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(construction(args)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        ..Default::default()
    }
}

/// A one-class program holding a read of the field, and a `Rows(slots)`
/// constructor whose body stores `value` into it.
fn ctor_program(value: HirExpr) -> HirProgram {
    let mut p = program_with(vec![read_element(0)]);
    p.push_function(HirFunction {
        name: "Rows::__ctor".to_string(),
        kind: HirFunctionKind::Constructor {
            class: CLASS,
            self_param: ParamId::new(0),
        },
        params: vec![
            HirParameter {
                id: ParamId::new(0),
                name: "self".to_string(),
                ty: HirType::Ptr(Some(Box::new(HirType::User(CLASS)))),
                ..Default::default()
            },
            HirParameter {
                id: ParamId::new(1),
                name: "slots".to_string(),
                ty: HirType::I32,
                ..Default::default()
            },
        ],
        return_type: HirType::Unit,
        body: HirBlock::new(vec![store_field(0, value)], Span::dummy()),
        ..Default::default()
    });
    p
}

/// A count received as a constructor parameter folds when **every** construction
/// site passes the same compile-time constant — the field's length is a property
/// of the class, exactly as a locally-computed constant is.
#[test]
fn test_field_len_ctor_param_same_const_at_every_site_folds() {
    let mut p = ctor_program(new_array_of(param_read(1)));
    p.push_function(site_function("make_a", vec![int_literal(64)]));
    p.push_function(site_function("make_b", vec![int_literal(64)]));
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Const(64));
}

/// Two construction sites that disagree: neither value is *the* length, and
/// believing either un-guards the other's buffer.
#[test]
fn test_field_len_ctor_param_disagreeing_sites_keep_the_header() {
    let mut p = ctor_program(new_array_of(param_read(1)));
    p.push_function(site_function("make_a", vec![int_literal(64)]));
    p.push_function(site_function("make_b", vec![int_literal(32)]));
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Header);
}

/// A site that passes a runtime value disqualifies the field whole. The
/// asymmetry is the argument: a runtime site left folded would leave a smaller
/// buffer under the constructor's constant and un-guard the overrun.
#[test]
fn test_field_len_ctor_param_runtime_site_keeps_the_header() {
    let mut p = ctor_program(new_array_of(param_read(1)));
    p.push_function(site_function("make_a", vec![int_literal(64)]));
    p.push_function(site_function(
        "make_runtime",
        vec![expr(HirType::I32, HirExprKind::Local(LocalId::new(0)))],
    ));
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Header);
}

/// A count that reads a parameter in a **method** is not the constructor's,
/// even when the ids collide: `ParamId` is per-function, so resolving a
/// method's write through the constructor's sites would fold a runtime buffer
/// to the constructor's constant.
#[test]
fn test_field_len_method_param_never_reads_the_constructor_sites() {
    let mut p = ctor_program(new_array_of(param_read(1)));
    p.push_function(site_function("make", vec![int_literal(64)]));
    p.push_function(HirFunction {
        name: "Rows::resize".to_string(),
        kind: HirFunctionKind::Method {
            class: CLASS,
            self_param: ParamId::new(0),
        },
        params: vec![
            HirParameter {
                id: ParamId::new(0),
                name: "self".to_string(),
                ty: HirType::Ptr(Some(Box::new(HirType::User(CLASS)))),
                ..Default::default()
            },
            HirParameter {
                id: ParamId::new(1),
                name: "cap".to_string(),
                ty: HirType::I32,
                ..Default::default()
            },
        ],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![store_field(0, new_array_of(param_read(1)))],
            Span::dummy(),
        ),
        ..Default::default()
    });
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Header);
}

/// A class with a **second** constructor is left unkeyed, however well its
/// sites agree. A construction site does not name the constructor it calls and
/// a `ParamId` is per-function, so the second constructor's parameter 1 is a
/// different binding wearing the first's number: the write below would be
/// resolved through the first constructor's construction sites, folding the
/// second buffer to a constant its own parameter never held.
#[test]
fn test_field_len_a_second_constructor_keeps_the_header() {
    let mut p = ctor_program(new_array_of(param_read(1)));
    p.push_function(HirFunction {
        name: "Rows::__ctor_alt".to_string(),
        kind: HirFunctionKind::Constructor {
            class: CLASS,
            self_param: ParamId::new(0),
        },
        params: vec![
            HirParameter {
                id: ParamId::new(0),
                name: "self".to_string(),
                ty: HirType::Ptr(Some(Box::new(HirType::User(CLASS)))),
                ..Default::default()
            },
            HirParameter {
                id: ParamId::new(1),
                name: "spare".to_string(),
                ty: HirType::I32,
                ..Default::default()
            },
        ],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![store_field(0, new_array_of(param_read(1)))],
            Span::dummy(),
        ),
        ..Default::default()
    });
    p.push_function(site_function("make_a", vec![int_literal(64)]));
    p.push_function(site_function("make_b", vec![int_literal(64)]));
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Header);
}

/// The count is a value, not only a name: a parameter standing inside a product
/// folds the same way a bare one does — the shape every real capacity takes.
#[test]
fn test_field_len_ctor_param_inside_a_product_folds() {
    let mut p = ctor_program(new_array_of(arith(
        HirType::I32,
        ArithOp::Mul,
        param_read(1),
        int_literal(2),
    )));
    p.push_function(site_function("make", vec![int_literal(32)]));
    run(&mut p);
    assert_eq!(stamp_of(&p, 0), HirLenSource::Const(64));
}

const BUFFER: LocalId = LocalId::new(7);

/// `let <BUFFER> = <init>;`
fn declare_buffer(init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: BUFFER,
            name: "table".to_string(),
            ty: dyn_arr(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )
}

/// `<BUFFER> = <value>;`
fn rebind_buffer(value: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(BUFFER),
                value: Box::new(value),
            }),
        )),
        Span::dummy(),
    )
}

fn buffer_read() -> HirExpr {
    expr(dyn_arr(), HirExprKind::Local(BUFFER))
}

/// A field filled from a local declared with a counted buffer has that count:
/// the local's counted allocation is the one the field then holds.
#[test]
fn test_field_len_field_filled_from_a_counted_local_folds_the_count() {
    let mut p = program_with(vec![
        declare_buffer(malloc(8)),
        store_field(0, buffer_read()),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 2), HirLenSource::Const(8));
}

/// The local holds another buffer by the time it is stored: its declared count
/// describes a buffer the field never receives.
#[test]
fn test_field_len_field_filled_from_a_rebound_local_keeps_the_header() {
    let mut p = program_with(vec![
        declare_buffer(malloc(8)),
        rebind_buffer(malloc(2)),
        store_field(0, buffer_read()),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 3), HirLenSource::Header);
}

/// A local declared with a runtime count has no count to hand the field.
#[test]
fn test_field_len_field_filled_from_a_runtime_sized_local_keeps_the_header() {
    let mut p = program_with(vec![
        declare_buffer(new_array_of(param_read(1))),
        store_field(0, buffer_read()),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 2), HirLenSource::Header);
}

/// Two writes agree only when both counts do, whichever way each was spelled.
#[test]
fn test_field_len_local_and_direct_writes_of_different_counts_keep_the_header() {
    let mut p = program_with(vec![
        declare_buffer(malloc(8)),
        store_field(0, buffer_read()),
        store_field(0, malloc(4)),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 3), HirLenSource::Header);
}

#[test]
fn test_field_len_local_and_direct_writes_of_one_count_fold() {
    let mut p = program_with(vec![
        declare_buffer(malloc(8)),
        store_field(0, buffer_read()),
        store_field(0, malloc(8)),
        read_element(0),
    ]);
    run(&mut p);
    assert_eq!(stamp_of(&p, 3), HirLenSource::Const(8));
}
