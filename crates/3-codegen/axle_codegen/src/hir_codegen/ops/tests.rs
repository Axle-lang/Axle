//! Integration tests for arithmetic / comparison / logical /
//! bitwise / unary lowering. Each compiles a minimal
//! `HirProgram` via `compile_hir_to_module` and inspects the
//! produced LLVM IR for the expected op shape.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, ArithExactness, ArithOp, BitOp, BoundsCheckPolicy, CmpOp, HirExpr, HirExprKind,
    HirLenSource, HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType,
    IndexSignedness, ParamAbiAttrs, ParamId, ScalarSignedness, SlotClass, UnaryOp,
};

use axle_codegen_kernel::ir::Context;

use crate::hir_codegen::compile_hir_to_module;
use crate::hir_codegen::test_support::fn_from_stmts as fn_with;

fn int_lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

#[test]
fn arith_add_compiles() {
    let ctx = Context::new();
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(int_lit(2)),
            rhs: Box::new(int_lit(3)),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::I32, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

#[test]
fn cmp_less_than_compiles() {
    let ctx = Context::new();
    let cmp = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op: CmpOp::Less,
            lhs: Box::new(int_lit(1)),
            rhs: Box::new(int_lit(2)),
            unified_ty: HirType::I32,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::Bool, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

#[test]
fn bit_xor_compiles() {
    let ctx = Context::new();
    let xor = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            signedness: Default::default(),
            op: BitOp::Xor,
            lhs: Box::new(int_lit(0xff)),
            rhs: Box::new(int_lit(0x0f)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(xor)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::I32, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// Regression: `i32 + i64 → i64` must produce an `sext` on the
/// LHS so both operands feed `build_int_add` at the same width.
/// Uses a parameter for the `i32` side so LLVM's constant folder
/// can't collapse the `sext` away.
#[test]
fn arith_i32_plus_i64_sign_extends_lhs() {
    use axle_hir::{HirParameter, ParamId};
    let ctx = Context::new();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IntLiteral(2),
    );
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut f = fn_with("add64", HirType::I64, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::I32,
        ownership: OwnershipKind::Borrowed,
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("sext"),
        "expected sext on i32 operand; IR was:\n{}",
        ir,
    );
}

/// `i32 + f64 → f64` must `sitofp` the integer operand so the
/// add is `fadd`, not a type-mismatched `add`. Parameter trick
/// same as above keeps the cast instruction out of the constant
/// folder's reach.
#[test]
fn arith_int_plus_float_converts_int_to_float() {
    let ctx = Context::new();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::FloatLiteral(1.5),
    );
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::F64,
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut f = fn_with("addf", HirType::F64, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::I32,
        ownership: OwnershipKind::Borrowed,
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("sitofp"),
        "expected sitofp on the i32 operand; IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("fadd"),
        "expected fadd (not add) once the int is widened; IR was:\n{}",
        ir,
    );
}

/// `!b` on a plain bool lowers through the general `build_not` path
/// (the operand is an `i1` that is not a `trunc i8 → i1`, so the
/// `bool[i]` peephole does not fire) and produces verifiable IR.
#[test]
fn unary_logical_not_bool_compiles() {
    let ctx = Context::new();
    let not = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::Unary(axle_hir::HirUnaryExpr {
            op: UnaryOp::LogicalNot,
            operand: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Bool,
                HirExprKind::BoolLiteral(true),
            )),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(not)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::Bool, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// Reading a `bool[N]` element yields the `trunc i8 → i1` shape the
/// `!`-peephole rewrites to `icmp eq i8 src, 0`. The peephole erases
/// the bypassed `trunc` only when it has no remaining uses; the IR
/// must verify either way. Here the trunc feeds only the `!`, so the
/// erase fires and the module stays well-formed.
#[test]
fn unary_logical_not_over_bool_index_verifies() {
    use axle_hir::{ArraySize, HirParameter, ParamId};
    let ctx = Context::new();
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::Bool),
        size: ArraySize::Static(4),
    };
    // `arr[0]` — produces `load i8` + `trunc i8 → i1`.
    let index = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::Index(axle_hir::HirIndexExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                arr_ty.clone(),
                HirExprKind::Param(ParamId::new(0)),
            )),
            idx: Box::new(int_lit(0)),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Elided,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let not = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::Unary(axle_hir::HirUnaryExpr {
            op: UnaryOp::LogicalNot,
            operand: Box::new(index),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(not)), Span::dummy());
    let mut f = fn_with("f", HirType::Bool, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "arr".into(),
        ty: arr_ty,
        ownership: OwnershipKind::Borrowed,
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// Build `fn f(a : i64, b : i64) : i64 { return a <op> b; }` over two
/// opaque params (so the shift isn't constant-folded away) and return
/// the emitted IR. Drives the shift-flavour tests.
#[cfg(test)]
fn shift_over_two_params_ir(op: axle_hir::BitOp) -> String {
    let ctx = Context::new();
    let mk_param = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let shift = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            signedness: Default::default(),
            op,
            lhs: Box::new(mk_param(0)),
            rhs: Box::new(mk_param(1)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(shift)), Span::dummy());
    let mut f = fn_with("f", HirType::I64, vec![ret]);
    for (i, name) in ["a", "b"].iter().enumerate() {
        f.params.push(HirParameter {
            id: ParamId::new(i as u32),
            name: (*name).into(),
            ty: HirType::I64,
            ..Default::default()
        });
    }
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    m.ir_text()
}

/// `a >>> b` (logical) must lower to LLVM `lshr` (zero-fill), never the
/// sign-replicating `ashr` — the distinction that lets a rotate written
/// with `>>>` fold to a funnel shift.
#[test]
fn bit_ushr_lowers_to_lshr() {
    let ir = shift_over_two_params_ir(BitOp::Ushr);
    assert!(
        ir.contains("lshr"),
        "`>>>` must lower to lshr — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("ashr"),
        "`>>>` must NOT lower to ashr — IR was:\n{}",
        ir,
    );
}

/// `a >> b` (arithmetic) stays `ashr` — the existing sign-replicating
/// behaviour is unchanged by the addition of `>>>`.
#[test]
fn bit_shr_lowers_to_ashr() {
    let ir = shift_over_two_params_ir(BitOp::Shr);
    assert!(
        ir.contains("ashr"),
        "`>>` must lower to ashr — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("lshr"),
        "`>>` must NOT lower to lshr — IR was:\n{}",
        ir,
    );
}

#[test]
fn unary_neg_compiles() {
    let ctx = Context::new();
    let neg = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Unary(axle_hir::HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(int_lit(5)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(neg)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::I32, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// Build `fn f(a : i32, b : i32) : i32 { return a <op> b; }` over two
/// opaque params (so the divisor isn't a folded constant) and return the
/// emitted IR. Used by the division-guard tests.
#[cfg(test)]
fn binop_over_two_params_ir(op: ArithOp) -> String {
    binop_with_claim_ir(op, ArithExactness::Wrapping)
}

/// [`binop_over_two_params_ir`] with `exactness` stamped on the operation.
fn binop_with_claim_ir(op: ArithOp, exactness: ArithExactness) -> String {
    let ctx = Context::new();
    let mk_param = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let arith = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(mk_param(0)),
            rhs: Box::new(mk_param(1)),
            unified_ty: HirType::I32,
            exactness,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(arith)), Span::dummy());
    let mut f = fn_with("f", HirType::I32, vec![ret]);
    for (i, name) in ["a", "b"].iter().enumerate() {
        f.params.push(HirParameter {
            id: ParamId::new(i as u32),
            name: (*name).into(),
            ty: HirType::I32,
            ..Default::default()
        });
    }
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    m.ir_text()
}

/// A non-constant `a / b` must emit the signed-div UB guard: both the
/// `r == 0` and the `INT_MIN / -1` overflow checks, branching to the
/// abort block. A missing guard would let LLVM see the poison shape.
#[test]
fn arith_div_emits_signed_guard() {
    let ir = binop_over_two_params_ir(ArithOp::Div);
    assert!(
        ir.contains("sdiv.guard.rzero") && ir.contains("sdiv.guard.bad"),
        "non-const signed div must emit the zero + overflow guard — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("sdiv.guard.panic"),
        "the signed-div guard must branch to its abort block — IR was:\n{}",
        ir,
    );
}

/// `a / 7` (a constant non-zero, non-`-1` divisor) must elide the guard:
/// neither UB shape can fire, so `is_const_signed_div_safe` skips it.
#[test]
fn arith_div_const_divisor_elides_guard() {
    let ctx = Context::new();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let div = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Div,
            lhs: Box::new(lhs),
            rhs: Box::new(int_lit(7)),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(div)), Span::dummy());
    let mut f = fn_with("f", HirType::I32, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::I32,
        ..Default::default()
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        !ir.contains("sdiv.guard"),
        "a constant non-zero divisor must elide the signed-div guard — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("sdiv "),
        "a constant non-zero divisor is strength-reduced to a magic multiply, so \
         no bare sdiv survives (nor the guard) — IR was:\n{}",
        ir,
    );
}

/// A `<4 x i32>` **unsigned** vector `Div` must guard a zero divisor lane
/// only — never the signed `INT_MIN / -1` overflow lane, which would
/// wrongly abort valid unsigned operands like `255 / 255`.
#[test]
fn arith_vector_unsigned_div_guards_zero_only() {
    let ctx = Context::new();
    // The lane type is what makes the vector unsigned — there is no separate
    // flag to set, and `U32` is the whole of the claim.
    let vec_ty = HirType::Vec {
        elem: Box::new(HirType::U32),
        lanes: 4,
    };
    let mk_param = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            vec_ty.clone(),
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let div = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        vec_ty.clone(),
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Div,
            lhs: Box::new(mk_param(0)),
            rhs: Box::new(mk_param(1)),
            unified_ty: vec_ty.clone(),
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(div)), Span::dummy());
    let mut f = fn_with("f", vec_ty.clone(), vec![ret]);
    for i in 0..2 {
        f.params.push(HirParameter {
            id: ParamId::new(i),
            name: format!("v{i}"),
            ty: vec_ty.clone(),
            ..Default::default()
        });
    }
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("vdiv.guard.rzero"),
        "unsigned vector div must guard the zero divisor lane — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("vdiv.guard.lmin") && !ir.contains("vdiv.guard.ovf"),
        "unsigned vector div must NOT emit the signed overflow lane — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("udiv"),
        "unsigned vector div must lower to udiv — IR was:\n{}",
        ir,
    );
}

/// `q == null` must compare pointers directly with `icmp` (the
/// `cmp_pointers` fast path), not detour through the numeric coercion.
#[test]
fn cmp_pointer_eq_uses_icmp() {
    let ctx = Context::new();
    let ptr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ptr_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let null = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Nullable(Box::new(HirType::I32)),
        HirExprKind::NullLiteral,
    );
    let cmp = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op: CmpOp::Eq,
            lhs: Box::new(lhs),
            rhs: Box::new(null),
            unified_ty: ptr_ty.clone(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
    let mut f = fn_with("f", HirType::Bool, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "q".into(),
        ty: ptr_ty,
        ..Default::default()
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("icmp eq ptr"),
        "pointer == null must lower to `icmp eq ptr` — IR was:\n{}",
        ir,
    );
}

/// `string == string` must route to the stdlib `__stringEquals`
/// content-equality call, not a pointer `icmp`.
#[test]
fn cmp_string_eq_calls_string_equals() {
    let ctx = Context::new();
    let mk_param = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let cmp = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op: CmpOp::Eq,
            lhs: Box::new(mk_param(0)),
            rhs: Box::new(mk_param(1)),
            unified_ty: HirType::String,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
    let mut f = fn_with("f", HirType::Bool, vec![ret]);
    for (i, n) in ["s", "t"].iter().enumerate() {
        f.params.push(HirParameter {
            id: ParamId::new(i as u32),
            name: (*n).into(),
            ty: HirType::String,
            ..Default::default()
        });
    }
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("stringEquals"),
        "string == string must call __stringEquals — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("icmp eq ptr"),
        "string == must NOT lower to a pointer icmp — IR was:\n{}",
        ir,
    );
}

/// `char + char` must reconcile widths through `coerce_numeric`'s new
/// `Char` arm (Char → i32), producing a well-typed `add i32`. The
/// regression this guards: a mixed-width char/int operand pair feeding
/// `build_int_add` two different widths (a bitcode-reader reject).
#[test]
fn arith_char_add_compiles_as_i32() {
    let ctx = Context::new();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Char,
        HirExprKind::Param(ParamId::new(0)),
    );
    // An i32 literal LHS reconciled against a Char result exercises the
    // width-matching path the new arm provides.
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(1),
    );
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Char,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::Char,
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut f = fn_with("f", HirType::Char, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "c".into(),
        ty: HirType::Char,
        ..Default::default()
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("add i32"),
        "char arith must reconcile to a well-typed `add i32` — IR was:\n{}",
        ir,
    );
}

/// Build `param >> 1` on `ty`, with `signedness` as the stamp, and return the
/// emitted IR. A parameter rather than a literal on the shifted side so LLVM's
/// constant folder cannot collapse the shift and hide which one was emitted.
fn shift_right_ir(ty: HirType, signedness: axle_hir::ScalarSignedness) -> String {
    let ctx = Context::new();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::IntLiteral(1),
    );
    let shr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            signedness,
            op: BitOp::Shr,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(shr)), Span::dummy());
    let mut f = fn_with("shr", ty.clone(), vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty,
        ownership: OwnershipKind::Borrowed,
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    m.ir_text()
}

/// Regression: `>>` picked its instruction from the **operator** — `Shr` meant
/// `ashr` unconditionally — so `u32(4000000000) >> 1` answered 4147483648
/// instead of 2000000000. Well-formed IR computing the wrong number, with
/// nothing downstream to report it.
///
/// The instruction is the *type's* to choose: keep the sign on a signed value,
/// shift in zeros on an unsigned one. Revert the stamp read in `ops::bit` and
/// this goes red.
#[test]
fn test_shift_right_unsigned_emits_lshr_not_ashr() {
    let ir = shift_right_ir(HirType::U32, ScalarSignedness::Unsigned);
    assert!(
        ir.contains("lshr"),
        "an unsigned `>>` must shift in zeros; IR was:\n{ir}"
    );
    assert!(
        !ir.contains("ashr"),
        "an unsigned `>>` must not preserve a sign bit it does not have; IR was:\n{ir}"
    );
}

/// The other half of the same claim: a signed `>>` must stay arithmetic.
/// Without it, a fix for the unsigned case that simply swapped the opcode
/// would pass the test above and silently break every signed shift.
#[test]
fn test_shift_right_signed_stays_ashr() {
    let ir = shift_right_ir(HirType::I32, ScalarSignedness::Signed);
    assert!(
        ir.contains("ashr"),
        "a signed `>>` must preserve the sign; IR was:\n{ir}"
    );
    assert!(
        !ir.contains("lshr"),
        "a signed `>>` must not shift in zeros; IR was:\n{ir}"
    );
}

/// `>>>` asks for the logical shift outright, so it is logical on both
/// signednesses — that is the whole point of having a second spelling. A stamp
/// read that routed `Ushr` through the signedness would make `i32 >>> 1`
/// arithmetic and erase the only way to write a logical shift on a signed
/// value.
#[test]
fn test_unsigned_shift_operator_is_logical_on_a_signed_type() {
    let ctx = Context::new();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let ushr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            signedness: ScalarSignedness::Signed,
            op: BitOp::Ushr,
            lhs: Box::new(lhs),
            rhs: Box::new(int_lit(1)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(ushr)), Span::dummy());
    let mut f = fn_with("ushr", HirType::I32, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::I32,
        ownership: OwnershipKind::Borrowed,
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("lshr") && !ir.contains("ashr"),
        "`>>>` is logical whatever the operand's signedness; IR was:\n{ir}"
    );
}

/// Build `fn f(a : <lanes x elem>, b : <lanes x elem>) { return a <op> b; }`
/// with `signedness` as the stamp, and return the emitted IR. Parameters on
/// both sides keep the constant folder from collapsing the instruction.
fn vector_bit_ir(elem: HirType, lanes: u32, op: BitOp, signedness: ScalarSignedness) -> String {
    let ctx = Context::new();
    let vec_ty = HirType::Vec {
        elem: Box::new(elem),
        lanes,
    };
    let mk_param = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            vec_ty.clone(),
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let bit = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        vec_ty.clone(),
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            signedness,
            op,
            lhs: Box::new(mk_param(0)),
            rhs: Box::new(mk_param(1)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(bit)), Span::dummy());
    let mut f = fn_with("f", vec_ty.clone(), vec![ret]);
    for i in 0..2 {
        f.params.push(HirParameter {
            id: ParamId::new(i),
            name: format!("v{i}"),
            ty: vec_ty.clone(),
            ..Default::default()
        });
    }
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    m.ir_text()
}

/// A signed-lane `>>` keeps each lane's sign, exactly as the scalar does.
#[test]
fn test_vector_shift_right_signed_lanes_emits_ashr() {
    let ir = vector_bit_ir(HirType::I32, 8, BitOp::Shr, ScalarSignedness::Signed);
    assert!(ir.contains("ashr <8 x i32>"), "IR was:\n{ir}");
    assert!(
        !ir.contains("lshr"),
        "a signed lane must not shift in zeros; IR was:\n{ir}"
    );
}

/// The unsigned twin: an unsigned lane has no sign bit to replicate. The
/// vector path reads the stamp, not the operator, or `u32x8 >> 1` answers
/// with the high lanes filled with ones.
#[test]
fn test_vector_shift_right_unsigned_lanes_emits_lshr() {
    let ir = vector_bit_ir(HirType::U32, 8, BitOp::Shr, ScalarSignedness::Unsigned);
    assert!(ir.contains("lshr <8 x i32>"), "IR was:\n{ir}");
    assert!(
        !ir.contains("ashr"),
        "an unsigned lane must not keep a sign; IR was:\n{ir}"
    );
}

/// `>>>` is logical on signed lanes too — the spelling exists to ask for it.
#[test]
fn test_vector_logical_shift_on_signed_lanes_emits_lshr() {
    let ir = vector_bit_ir(HirType::I32, 8, BitOp::Ushr, ScalarSignedness::Signed);
    assert!(ir.contains("lshr <8 x i32>"), "IR was:\n{ir}");
    assert!(
        !ir.contains("ashr"),
        "`>>>` is never arithmetic; IR was:\n{ir}"
    );
}

#[test]
fn test_vector_shift_left_emits_shl() {
    let ir = vector_bit_ir(HirType::I32, 16, BitOp::Shl, ScalarSignedness::Signed);
    assert!(ir.contains("shl <16 x i32>"), "IR was:\n{ir}");
}

/// `& | ^` each lower to the one lane-wise instruction of the same name.
#[test]
fn test_vector_and_or_xor_emit_lane_wise_instructions() {
    for (op, opcode) in [(BitOp::And, "and"), (BitOp::Or, "or"), (BitOp::Xor, "xor")] {
        let ir = vector_bit_ir(HirType::I16, 16, op, ScalarSignedness::Signed);
        let expected = format!("{opcode} <16 x i16>");
        assert!(
            ir.contains(&expected),
            "expected `{expected}`; IR was:\n{ir}"
        );
    }
}

/// `~v` is `v ^ -1` on every lane.
#[test]
fn test_vector_complement_xors_every_lane_with_all_ones() {
    let ctx = Context::new();
    let vec_ty = HirType::Vec {
        elem: Box::new(HirType::I32),
        lanes: 8,
    };
    let not = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        vec_ty.clone(),
        HirExprKind::Unary(axle_hir::HirUnaryExpr {
            op: UnaryOp::BitNot,
            operand: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                vec_ty.clone(),
                HirExprKind::Param(ParamId::new(0)),
            )),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(not)), Span::dummy());
    let mut f = fn_with("f", vec_ty.clone(), vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "v".into(),
        ty: vec_ty,
        ..Default::default()
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("xor <8 x i32>") && ir.contains("splat (i32 -1)"),
        "IR was:\n{ir}"
    );
}

/// Width reconciliation on `& | ^` is not cosmetic: it decides the high bits
/// the result carries. A `u32` with its top bit set, sign-extended into an
/// `i64`, sets all 32 high bits — and `&` keeps them.
///
/// The narrow operand is a parameter so the extension survives folding.
#[test]
fn test_bitand_widening_zero_extends_an_unsigned_operand() {
    let ctx = Context::new();
    let narrow = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::U32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let wide = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::U64,
        HirExprKind::IntLiteral(0xffff_ffff_ffff),
    );
    let and = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::U64,
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            signedness: ScalarSignedness::Unsigned,
            op: BitOp::And,
            lhs: Box::new(narrow),
            rhs: Box::new(wide),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(and)), Span::dummy());
    let mut f = fn_with("mask", HirType::U64, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::U32,
        ownership: OwnershipKind::Borrowed,
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("zext"),
        "an unsigned operand widens with zext; IR was:\n{ir}"
    );
    assert!(
        !ir.contains("sext"),
        "sign-extending an unsigned operand invents high bits `&` then keeps; IR was:\n{ir}"
    );
}

/// Each claim transcribes to exactly its flags: `NoSignedWrap` is `nsw` and
/// never `nuw` — `i + (-1)` is an unsigned wrap `nuw` would make poison — and
/// `NoWrap` is both.
#[test]
fn test_exactness_claim_transcribes_to_exactly_its_flags() {
    let signed = binop_with_claim_ir(ArithOp::Add, ArithExactness::NoSignedWrap);
    assert!(
        signed.contains("add nsw i32") && !signed.contains("nuw"),
        "`NoSignedWrap` must be `nsw` alone:\n{signed}"
    );
    let both = binop_with_claim_ir(ArithOp::Sub, ArithExactness::NoWrap);
    assert!(
        both.contains("sub nuw nsw i32"),
        "`NoWrap` must be `nuw nsw`:\n{both}"
    );
    let none = binop_with_claim_ir(ArithOp::Add, ArithExactness::Wrapping);
    assert!(
        !none.contains("nsw") && !none.contains("nuw"),
        "no claim, no flag:\n{none}"
    );
}

/// A product carries no flag whatever it is stamped: it can wrap onto any
/// value, so no sign argument reaches it, and the reader must not transcribe
/// a claim a writer could only have made in error.
#[test]
fn test_exactness_claim_on_a_product_emits_no_flag() {
    let ir = binop_with_claim_ir(ArithOp::Mul, ArithExactness::NoWrap);
    assert!(
        ir.contains("mul i32") && !ir.contains("nsw") && !ir.contains("nuw"),
        "a product stays wrapping:\n{ir}"
    );
}
