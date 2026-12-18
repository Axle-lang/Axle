//! Integration tests for arithmetic / comparison / logical /
//! bitwise / unary lowering. Each compiles a minimal
//! `HirProgram` via `compile_hir_to_module` and inspects the
//! produced LLVM IR for the expected op shape.

use axle_common::abi::symbol;
use axle_common::strength_reduce::{
    SDIV_AUX_ADD_BIAS, SDIV_AUX_ADD_OFFSET_BITS, SDIV_AUX_FIELD_BITS,
};
use axle_common::{strength_reduce, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, UnaryOp};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    AccessBytes, ArithFit, ArithOverflow, DivFacts, DivGuard, FpMode, HirLenSource,
    IndexSignedness, OverflowSafety, ParamAbiAttrs, ProvenRange, SlotClass,
};
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use crate::error::{msg, CodegenError};
use crate::labels;
use crate::ops::overflow::assert_unproven_plain;
use crate::opt_level::OptLevel;
use crate::test_support::fn_from_stmts as fn_with;
use crate::{compile_hir_to_module, compile_hir_to_module_with_meta_and_opts, CodegenOptions};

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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
        HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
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
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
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
    use axle_hir_core::ids::ParamId;

    use axle_hir::program::HirParameter;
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
        ..Default::default()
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
        ..Default::default()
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
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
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
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::program::HirParameter;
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
        HirExprKind::Index(axle_hir::expr::HirIndexExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                arr_ty.clone(),
                HirExprKind::Param(ParamId::new(0)),
            )),
            idx: Box::new(int_lit(0)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::synthesised_in_bounds(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let not = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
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
        ..Default::default()
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// Build `fn f(a : i64, b : i64) : i64 { return a <op> b; }` over two
/// opaque params (so the shift isn't constant-folded away) and return
/// the emitted IR. Drives the shift-flavour tests.
fn shift_over_two_params_ir(op: axle_hir_core::ops::BitOp) -> String {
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
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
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
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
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
fn binop_over_two_params_ir(op: ArithOp) -> String {
    binop_with_claim_ir(op, OverflowClaim::Wrapping)
}

/// What a fixture's integer operation says about its overflow: it wraps, or the
/// engine proved it stays inside its window (lowered to the flag the node's
/// signedness reads).
#[derive(Clone, Copy)]
enum OverflowClaim {
    Wrapping,
    Proven,
}

impl OverflowClaim {
    fn safety(self) -> OverflowSafety {
        match self {
            OverflowClaim::Wrapping => OverflowSafety::of(ArithOverflow::Wrapping),
            OverflowClaim::Proven => OverflowSafety {
                meaning: ArithOverflow::Exact,
                fit: Stamped::new(
                    ArithFit::Proven,
                    PassId::ArithFit,
                    Reason::OperandsFitTheWindow,
                ),
            },
        }
    }
}

/// [`binop_over_two_params_ir`] with `exactness` stamped on the operation.
fn binop_with_claim_ir(op: ArithOp, exactness: OverflowClaim) -> String {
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(mk_param(0)),
            rhs: Box::new(mk_param(1)),
            unified_ty: HirType::I32,
            exactness: exactness.safety(),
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
        HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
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
        HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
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
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
    assert_unproven_plain(&ir, "llvm.sadd.with.overflow.i32", "add i32");
}

/// Build `param >> 1` on `ty`, with `signedness` as the stamp, and return the
/// emitted IR. A parameter rather than a literal on the shifted side so LLVM's
/// constant folder cannot collapse the shift and hide which one was emitted.
fn shift_right_ir(ty: HirType, signedness: axle_hir_core::ty::ScalarSignedness) -> String {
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
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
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
        ..Default::default()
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
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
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
        ..Default::default()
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
    let hir = vector_bit_program(elem, lanes, op, signedness);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    m.ir_text()
}

/// The program `vector_bit_ir` compiles, left uncompiled so a test can ask for
/// its refusal instead of its IR.
fn vector_bit_program(
    elem: HirType,
    lanes: u32,
    op: BitOp,
    signedness: ScalarSignedness,
) -> HirProgram {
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
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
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
    hir
}

/// Lanes of an `f32x4`, the float shape sema's bitwise rule refuses.
const FLOAT_LANES: u32 = 4;

/// A float-lane operand reaching the bitwise lowerer is the typed internal
/// error, never an `and` over floats. Red if `integer_lanes` drops its
/// float-element check: the program then compiles or fails in the verifier.
#[test]
fn test_vector_bitwise_float_lanes_are_refused_with_the_sema_leak_message() {
    let hir = vector_bit_program(
        HirType::F32,
        FLOAT_LANES,
        BitOp::And,
        ScalarSignedness::Signed,
    );
    let ctx = Context::new();
    let errors = compile_hir_to_module(&hir, &ctx, "t").expect_err("float lanes are refused");
    assert!(
        errors.iter().any(|e| e
            .to_string()
            .contains(msg::VECTOR_BIT_FLOAT_LANES_LEAKED_PAST_SEMA)),
        "the refusal names the sema leak; got {errors:?}"
    );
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
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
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
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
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
        ..Default::default()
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

/// A proven operation transcribes to the flag its node's signedness reads:
/// `nsw` for a signed type and never `nuw` — `i + (-1)` is an unsigned wrap
/// `nuw` would make poison.
#[test]
fn test_proven_claim_transcribes_to_exactly_its_flags() {
    let signed = binop_with_claim_ir(ArithOp::Add, OverflowClaim::Proven);
    assert!(
        signed.contains("add nsw i32") && !signed.contains("nuw"),
        "a proven signed sum must be `nsw` alone:\n{signed}"
    );
    let difference = binop_with_claim_ir(ArithOp::Sub, OverflowClaim::Proven);
    assert!(
        difference.contains("sub nsw i32") && !difference.contains("nuw"),
        "a proven signed difference must be `nsw` alone:\n{difference}"
    );
    let none = binop_with_claim_ir(ArithOp::Add, OverflowClaim::Wrapping);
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
    let ir = binop_with_claim_ir(ArithOp::Mul, OverflowClaim::Proven);
    assert!(
        ir.contains("mul i32") && !ir.contains("nsw") && !ir.contains("nuw"),
        "a product stays wrapping:\n{ir}"
    );
}

/// A power-of-two divisor, which the strength reduction turns into a shift or a mask.
const POW2_DIVISOR: i128 = 8;
/// The upper bound of an operand range sema proved non-negative.
const PROVEN_HI: i128 = 100;
/// The magnitude of an operand range whose lower bound is negative.
const SIGNED_BOUND: i128 = 4;

/// Appends one parameter per entry of `tys` to `f`, numbered from zero.
fn push_params(f: &mut HirFunction, tys: &[HirType]) {
    for (i, ty) in tys.iter().enumerate() {
        f.params.push(HirParameter {
            id: ParamId::new(i as u32),
            name: format!("p{i}"),
            ty: ty.clone(),
            ..Default::default()
        });
    }
}

/// Compiles `f` as the only function of a program, checks that it verifies, and
/// returns its IR.
fn verified_ir(f: HirFunction) -> String {
    verified_ir_with(f, CodegenOptions::default())
}

/// [`verified_ir`] under explicit codegen options.
fn verified_ir_with(f: HirFunction, opts: CodegenOptions) -> String {
    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module_with_meta_and_opts(
        &hir,
        &ctx,
        "t",
        &StdlibMetadata::with_defaults(),
        opts,
    )
    .unwrap();
    m.verify().unwrap();
    m.ir_text()
}

/// The stamped range of a division operand that the interval analysis proved lies in
/// `lo..=hi`.
fn proven_range(lo: i128, hi: i128) -> Stamped<ProvenRange> {
    Stamped::conservative(ProvenRange::Proven(Interval::range(lo, hi)))
}

/// Builds `fn f(a : <ty>, b : <ty>) : <ty> { return a <op> b; }` with `div` as the
/// node's sema facts and `signedness` as its stamp, and returns the IR. The right
/// operand is `rhs`: a parameter keeps the divisor opaque, a literal reaches the
/// constant path.
fn div_ir(
    ty: HirType,
    op: ArithOp,
    signedness: ScalarSignedness,
    div: Option<DivFacts>,
    rhs: HirExprKind,
) -> String {
    div_ir_with(ty, op, signedness, div, rhs, CodegenOptions::default())
}

/// [`div_ir`] under explicit codegen options.
fn div_ir_with(
    ty: HirType,
    op: ArithOp,
    signedness: ScalarSignedness,
    div: Option<DivFacts>,
    rhs: HirExprKind,
    opts: CodegenOptions,
) -> String {
    let operand =
        |kind: HirExprKind| HirExpr::new(HirNodeId::new(0), Span::dummy(), ty.clone(), kind);
    let arith = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: div.map(Box::new),
            signedness,
            op,
            lhs: Box::new(operand(HirExprKind::Param(ParamId::new(0)))),
            rhs: Box::new(operand(rhs)),
            unified_ty: ty.clone(),
            exactness: Default::default(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(arith)), Span::dummy());
    let mut f = fn_with("f", ty.clone(), vec![ret]);
    push_params(&mut f, &[ty.clone(), ty.clone()]);
    verified_ir_with(f, opts)
}

/// Builds `fn f(a : <ty>, b : <ty>) : bool { return a <op> b; }` over two parameters,
/// with `signedness` as the comparison's stamp, and returns the IR.
fn cmp_ir(ty: HirType, op: CmpOp, signedness: ScalarSignedness) -> String {
    let operand = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let cmp = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
            signedness,
            op,
            lhs: Box::new(operand(0)),
            rhs: Box::new(operand(1)),
            unified_ty: ty.clone(),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
    let mut f = fn_with("f", HirType::Bool, vec![ret]);
    push_params(&mut f, &[ty.clone(), ty.clone()]);
    verified_ir(f)
}

/// Builds `fn f(a : <lhs>, b : <rhs>) : <lhs> { return a <op> b; }` over two
/// parameters of different widths, and returns the IR.
fn shift_with_counts_ir(lhs: HirType, rhs: HirType, op: BitOp) -> String {
    let lhs_expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        lhs.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let rhs_expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        rhs.clone(),
        HirExprKind::Param(ParamId::new(1)),
    );
    let shift = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        lhs.clone(),
        HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
            signedness: Default::default(),
            op,
            lhs: Box::new(lhs_expr),
            rhs: Box::new(rhs_expr),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(shift)), Span::dummy());
    let mut f = fn_with("f", lhs.clone(), vec![ret]);
    push_params(&mut f, &[lhs, rhs]);
    verified_ir(f)
}

/// Builds `fn f(a : <operand>) : <result> { return <op> a; }` over one parameter, and
/// returns the IR.
fn unary_over_param_ir(op: UnaryOp, operand: HirType, result: HirType) -> String {
    let param = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        operand.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let unary = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        result.clone(),
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
            op,
            operand: Box::new(param),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(unary)), Span::dummy());
    let mut f = fn_with("f", result, vec![ret]);
    push_params(&mut f, &[operand]);
    verified_ir(f)
}

/// `fn f(a : i32) : i32 { return -a; }` with `exactness` stamped on the negation.
fn neg_with_claim_ir(exactness: OverflowClaim) -> String {
    let param = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let negation = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: exactness.safety(),
            op: UnaryOp::Neg,
            operand: Box::new(param),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(negation)), Span::dummy());
    let mut f = fn_with("f", HirType::I32, vec![ret]);
    push_params(&mut f, &[HirType::I32]);
    verified_ir(f)
}

/// A negation whose operand sits above the minimum is a flagged `0 - a` with no
/// overflow intrinsic and no trap block.
#[test]
fn test_neg_proven_emits_a_flagged_subtraction_and_no_overflow_intrinsic() {
    let ir = neg_with_claim_ir(OverflowClaim::Proven);
    assert!(ir.contains("sub nsw i32 0,"), "IR was:\n{ir}");
    assert!(!ir.contains("with.overflow"), "IR was:\n{ir}");
}

/// A negation nothing proved lowers as the plain operator does: the checked
/// `0 - a` under a trapping policy, the plain `sub` under a wrapping one.
#[test]
fn test_neg_unproven_lowers_as_the_plain_operator() {
    let unproven = unary_over_param_ir(UnaryOp::Neg, HirType::I32, HirType::I32);
    assert_unproven_plain(&unproven, "llvm.ssub.with.overflow.i32", "sub i32 0,");
}

/// An unsigned `/` over parameters is `udiv`, and its guard is the zero-divisor test
/// alone: the `INT_MIN / -1` clause is a signed-only fault and would abort valid
/// unsigned operands.
#[test]
fn test_div_unsigned_operands_emit_udiv_with_zero_guard_only() {
    let ir = div_ir(
        HirType::U32,
        ArithOp::Div,
        ScalarSignedness::Unsigned,
        None,
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("udiv i32 "), "IR was:\n{ir}");
    assert!(ir.contains("udiv.guard.rzero"), "IR was:\n{ir}");
    assert!(
        !ir.contains("sdiv"),
        "an unsigned division must not lower to a signed one:\n{ir}"
    );
}

/// A signed `i32` division whose operands are both proven non-negative lowers to
/// `udiv`, and its zero-divisor guard still names a division by zero of the
/// written operation, never the unsigned instruction that carries it.
#[test]
fn test_div_signed_proven_nonneg_guard_message_names_no_signedness() {
    let ir = div_ir(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(DivFacts {
            lhs_range: proven_range(0, PROVEN_HI),
            rhs_range: proven_range(0, PROVEN_HI),
            ..Default::default()
        }),
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("udiv i32 "), "IR was:\n{ir}");
    assert!(
        ir.contains("integer division: divisor is zero"),
        "IR was:\n{ir}"
    );
    assert!(!ir.contains("unsigned division"), "IR was:\n{ir}");
}

/// An unsigned `%` is `urem`, never `srem`.
#[test]
fn test_rem_unsigned_operands_emit_urem() {
    let ir = div_ir(
        HirType::U32,
        ArithOp::Mod,
        ScalarSignedness::Unsigned,
        None,
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("urem i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("srem"), "IR was:\n{ir}");
}

/// A signed `%` faults on a zero divisor exactly as `/` does, so it carries the same
/// zero guard.
#[test]
fn test_rem_signed_operands_keep_the_zero_divisor_guard() {
    let ir = div_ir(
        HirType::I32,
        ArithOp::Mod,
        ScalarSignedness::Signed,
        None,
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("srem i32 "), "IR was:\n{ir}");
    assert!(ir.contains("sdiv.guard.rzero"), "IR was:\n{ir}");
}

/// A divisor sema proved positive removes the whole guard, so the division is the bare
/// hardware instruction.
#[test]
fn test_div_proven_positive_divisor_drops_the_guards() {
    let facts = DivFacts {
        guard: Stamped::conservative(DivGuard::ProvenPositiveDivisor),
        ..Default::default()
    };
    let ir = div_ir(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(facts),
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("sdiv i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("sdiv.guard"), "IR was:\n{ir}");
}

/// A dividend proven `>= 0` cannot be `INT_MIN`, so the overflow clause goes while the
/// zero clause stays and the division stays signed.
#[test]
fn test_div_non_negative_dividend_keeps_only_the_zero_guard() {
    let facts = DivFacts {
        lhs_range: proven_range(0, PROVEN_HI),
        ..Default::default()
    };
    let ir = div_ir(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(facts),
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("sdiv i32 "), "IR was:\n{ir}");
    assert!(ir.contains("sdiv.guard.rzero"), "IR was:\n{ir}");
    assert!(!ir.contains("sdiv.guard.bad"), "IR was:\n{ir}");
}

/// Both operands proven `>= 0` select the unsigned instruction, which has no overflow
/// shape to guard.
#[test]
fn test_div_both_operands_non_negative_selects_udiv() {
    let facts = DivFacts {
        lhs_range: proven_range(0, PROVEN_HI),
        rhs_range: proven_range(0, PROVEN_HI),
        ..Default::default()
    };
    let ir = div_ir(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(facts),
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("udiv i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("sdiv"), "IR was:\n{ir}");
}

/// A range that reaches below zero proves no sign, so the division stays signed.
#[test]
fn test_div_negative_lower_bound_keeps_signed_division() {
    let facts = DivFacts {
        lhs_range: proven_range(-SIGNED_BOUND, SIGNED_BOUND),
        rhs_range: proven_range(-SIGNED_BOUND, SIGNED_BOUND),
        ..Default::default()
    };
    let ir = div_ir(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(facts),
        HirExprKind::Param(ParamId::new(1)),
    );
    assert!(ir.contains("sdiv i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("udiv"), "IR was:\n{ir}");
}

/// An unsigned division by a power of two is a logical shift, not a hardware divide.
#[test]
fn test_div_unsigned_power_of_two_literal_is_a_logical_shift() {
    let ir = div_ir(
        HirType::U32,
        ArithOp::Div,
        ScalarSignedness::Unsigned,
        None,
        HirExprKind::IntLiteral(POW2_DIVISOR),
    );
    assert!(ir.contains("lshr i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("udiv"), "IR was:\n{ir}");
}

/// A signed division by a power of two is an arithmetic shift with a sign bias, so
/// the rounding is toward zero.
#[test]
fn test_div_signed_power_of_two_literal_is_sign_biased_shift() {
    let ir = div_ir(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        None,
        HirExprKind::IntLiteral(POW2_DIVISOR),
    );
    assert!(ir.contains("ashr i32 "), "IR was:\n{ir}");
    assert!(ir.contains("lshr i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("sdiv"), "IR was:\n{ir}");
}

/// An unsigned remainder by a power of two is a mask of the low bits.
#[test]
fn test_rem_unsigned_power_of_two_literal_masks_low_bits() {
    let ir = div_ir(
        HirType::U32,
        ArithOp::Mod,
        ScalarSignedness::Unsigned,
        None,
        HirExprKind::IntLiteral(POW2_DIVISOR),
    );
    assert!(ir.contains("and i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("urem"), "IR was:\n{ir}");
}

/// A signed `<` is `slt`: the stamp, not the type's spelling, picks the predicate.
#[test]
fn test_cmp_signed_less_than_emits_slt() {
    let ir = cmp_ir(HirType::I32, CmpOp::Less, ScalarSignedness::Signed);
    assert!(ir.contains("icmp slt i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("icmp ult"), "IR was:\n{ir}");
}

/// An unsigned `<` is `ult`, so a bit pattern with the top bit set is a large value.
#[test]
fn test_cmp_unsigned_less_than_emits_ult() {
    let ir = cmp_ir(HirType::U32, CmpOp::Less, ScalarSignedness::Unsigned);
    assert!(ir.contains("icmp ult i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("icmp slt"), "IR was:\n{ir}");
}

/// An unsigned `>=` is `uge`, not the strict `ugt`.
#[test]
fn test_cmp_unsigned_greater_equal_emits_uge() {
    let ir = cmp_ir(HirType::U32, CmpOp::GreaterEq, ScalarSignedness::Unsigned);
    assert!(ir.contains("icmp uge i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("icmp ugt"), "IR was:\n{ir}");
}

/// Float `!=` is unordered (`une`): a NaN operand makes it true, as IEEE requires.
#[test]
fn test_cmp_float_not_equal_is_unordered() {
    let ir = cmp_ir(HirType::F64, CmpOp::NotEq, ScalarSignedness::Signed);
    assert!(ir.contains("une double"), "IR was:\n{ir}");
    assert!(!ir.contains("oeq double"), "IR was:\n{ir}");
}

/// Float `==` is ordered (`oeq`): a NaN operand makes it false.
#[test]
fn test_cmp_float_equal_is_ordered() {
    let ir = cmp_ir(HirType::F64, CmpOp::Eq, ScalarSignedness::Signed);
    assert!(ir.contains("oeq double"), "IR was:\n{ir}");
    assert!(!ir.contains("une double"), "IR was:\n{ir}");
}

/// Each of `&`, `|`, `^` lowers to its own opcode and to no other.
#[test]
fn test_bit_and_or_xor_each_emit_their_own_opcode() {
    let and = shift_over_two_params_ir(BitOp::And);
    assert!(and.contains(" = and i64 "), "IR was:\n{and}");
    assert!(
        !and.contains(" = or i64 ") && !and.contains(" = xor i64 "),
        "IR was:\n{and}"
    );
    let or = shift_over_two_params_ir(BitOp::Or);
    assert!(or.contains(" = or i64 "), "IR was:\n{or}");
    assert!(
        !or.contains(" = and i64 ") && !or.contains(" = xor i64 "),
        "IR was:\n{or}"
    );
    let xor = shift_over_two_params_ir(BitOp::Xor);
    assert!(xor.contains(" = xor i64 "), "IR was:\n{xor}");
    assert!(
        !xor.contains(" = and i64 ") && !xor.contains(" = or i64 "),
        "IR was:\n{xor}"
    );
}

/// A shift count narrower than its left operand is zero-extended to the operand's
/// width: a count is never negative.
#[test]
fn test_shift_count_narrower_than_lhs_is_zero_extended() {
    let ir = shift_with_counts_ir(HirType::I64, HirType::I32, BitOp::Shl);
    assert!(ir.contains("zext i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("trunc"), "IR was:\n{ir}");
}

/// A shift count wider than its left operand is truncated to the operand's width.
#[test]
fn test_shift_count_wider_than_lhs_is_truncated() {
    let ir = shift_with_counts_ir(HirType::I32, HirType::I64, BitOp::Shl);
    assert!(ir.contains("trunc i64 "), "IR was:\n{ir}");
    assert!(ir.contains("shl i32 "), "IR was:\n{ir}");
}

/// Scalar `~` is `xor` with all ones, on the operand's own width.
#[test]
fn test_bitnot_scalar_xors_with_all_ones() {
    let ir = unary_over_param_ir(UnaryOp::BitNot, HirType::I32, HirType::I32);
    assert!(ir.contains("xor i32 "), "IR was:\n{ir}");
    assert!(ir.contains(", -1"), "IR was:\n{ir}");
    assert!(!ir.contains("sub i32"), "IR was:\n{ir}");
}

/// Negating a float is `fneg`, never an integer subtraction.
#[test]
fn test_negate_float_emits_fneg() {
    let ir = unary_over_param_ir(UnaryOp::Neg, HirType::F64, HirType::F64);
    assert!(ir.contains("fneg"), "IR was:\n{ir}");
    assert!(!ir.contains("sub "), "IR was:\n{ir}");
}

/// Negating an integer is `0 - x`: a subtraction over a zero left operand, the
/// overflow intrinsic's under a trapping policy.
#[test]
fn test_negate_int_subtracts_from_zero() {
    let ir = unary_over_param_ir(UnaryOp::Neg, HirType::I32, HirType::I32);
    assert_unproven_plain(&ir, "llvm.ssub.with.overflow.i32(i32 0, ", "sub i32 0,");
    assert!(!ir.contains("fneg"), "IR was:\n{ir}");
}

/// `!` on a plain `bool` is `xor` with `true`, with no comparison.
#[test]
fn test_logical_not_of_plain_bool_is_xor_with_true() {
    let ir = unary_over_param_ir(UnaryOp::LogicalNot, HirType::Bool, HirType::Bool);
    assert!(ir.contains("xor i1 "), "IR was:\n{ir}");
    assert!(!ir.contains("icmp"), "IR was:\n{ir}");
}

/// `!` over a `bool[N]` element compares the stored byte with zero rather than
/// flipping the truncated bit, so no `xor i1` survives.
#[test]
fn test_logical_not_over_bool_element_compares_the_stored_byte() {
    use axle_hir_core::ty::ArraySize;
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::Bool),
        size: ArraySize::Static(4),
    };
    let element = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::Index(axle_hir::expr::HirIndexExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                arr_ty.clone(),
                HirExprKind::Param(ParamId::new(0)),
            )),
            idx: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::synthesised_in_bounds(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let not = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
            op: UnaryOp::LogicalNot,
            operand: Box::new(element),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(not)), Span::dummy());
    let mut f = fn_with("f", HirType::Bool, vec![ret]);
    push_params(&mut f, &[arr_ty]);
    let ir = verified_ir(f);
    assert!(ir.contains("icmp eq i8 "), "IR was:\n{ir}");
    assert!(!ir.contains("xor i1"), "IR was:\n{ir}");
    assert!(
        !ir.contains(" = trunc i8 "),
        "the truncation the peephole bypassed must not survive:\n{ir}"
    );
}

// ---------------------------------------------------------------------------
// Shared fixtures for the comparison, constant-divisor and runtime-divisor
// lowering tests below.
// ---------------------------------------------------------------------------

/// Which side of a binary operator an operand sits on.
#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

/// An expression of `ty` carrying `kind`.
fn typed(ty: &HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty.clone(), kind)
}

/// The bare `null`, typed the way sema types it: a nullable with no payload.
fn null_literal() -> HirExpr {
    typed(&nullable_of(HirType::Unit), HirExprKind::NullLiteral)
}

/// Parameter `index`, read at `ty`.
fn param_of(ty: &HirType, index: u32) -> HirExpr {
    typed(ty, HirExprKind::Param(ParamId::new(index)))
}

/// `T | null` over `inner`.
fn nullable_of(inner: HirType) -> HirType {
    HirType::Nullable(Box::new(inner))
}

/// `fn f(p0 : params[0], ..) : ret { return expr; }`.
fn returning(ret: HirType, params: &[HirType], expr: HirExpr) -> HirFunction {
    let stmt = HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy());
    let mut f = fn_with("f", ret, vec![stmt]);
    push_params(&mut f, params);
    f
}

/// Compiles `f` and answers the refusals it must produce; a program that
/// compiles fails the calling test.
fn compile_refusals(f: HirFunction) -> Vec<CodegenError> {
    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    compile_hir_to_module(&hir, &ctx, "t").expect_err("the program must be refused")
}

/// Whether one of `errors` carries `message`.
fn refused_with(errors: &[CodegenError], message: &str) -> bool {
    errors.iter().any(|e| e.to_string().contains(message))
}

/// How many lines of `ir` contain `needle`.
fn count_lines(ir: &str, needle: &str) -> usize {
    ir.lines().filter(|line| line.contains(needle)).count()
}

/// Whether some `instruction` (opcode and type, as `ashr i32`) in `ir` has
/// `last_operand` as its final operand. Anchored on the operand's end so a
/// shift by `3` is not read as a shift by `31`.
fn has_instruction_ending(ir: &str, instruction: &str, last_operand: &str) -> bool {
    let opcode = format!(" = {instruction} ");
    let tail = format!(", {last_operand}");
    ir.lines()
        .any(|line| line.contains(&opcode) && line.trim_end().ends_with(&tail))
}

/// A comparison under test: its operand expressions, the parameters they read,
/// and what sema would have stamped on the node.
struct CmpFixture {
    lhs: HirExpr,
    rhs: HirExpr,
    params: Vec<HirType>,
    common: HirType,
    op: CmpOp,
    signedness: ScalarSignedness,
}

impl CmpFixture {
    /// `fn f(..) : bool { return lhs <op> rhs; }`.
    fn function(self) -> HirFunction {
        let compare = typed(
            &HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
                signedness: self.signedness,
                op: self.op,
                lhs: Box::new(self.lhs),
                rhs: Box::new(self.rhs),
                unified_ty: self.common,
            }),
        );
        returning(HirType::Bool, &self.params, compare)
    }

    /// The verified IR of the comparison.
    fn ir(self) -> String {
        verified_ir(self.function())
    }

    /// The refusals the comparison provokes.
    fn refusals(self) -> Vec<CodegenError> {
        compile_refusals(self.function())
    }
}

/// `p0 <op> p1` over parameters of `lhs` and `rhs` types, compared at `common`.
fn mixed_cmp_fixture(
    lhs: HirType,
    rhs: HirType,
    common: HirType,
    op: CmpOp,
    signedness: ScalarSignedness,
) -> CmpFixture {
    CmpFixture {
        lhs: param_of(&lhs, 0),
        rhs: param_of(&rhs, 1),
        params: vec![lhs, rhs],
        common,
        op,
        signedness,
    }
}

/// A tagged `i32 | null` against the bare `null` literal, which sits on `null_on`.
fn nullable_vs_null_ir(op: CmpOp, null_on: Side) -> String {
    let ty = nullable_of(HirType::I32);
    let value = param_of(&ty, 0);
    let null = null_literal();
    let (lhs, rhs) = match null_on {
        Side::Left => (null, value),
        Side::Right => (value, null),
    };
    CmpFixture {
        lhs,
        rhs,
        params: vec![ty.clone()],
        common: ty,
        op,
        signedness: ScalarSignedness::Signed,
    }
    .ir()
}

/// A tagged `inner | null` against a concrete `inner` parameter.
fn nullable_vs_value_ir(inner: HirType, op: CmpOp, signedness: ScalarSignedness) -> String {
    mixed_cmp_fixture(
        nullable_of(inner.clone()),
        inner.clone(),
        inner,
        op,
        signedness,
    )
    .ir()
}

/// A `string | null` parameter against a `string` parameter, the nullable one
/// on `nullable_on`.
fn nullable_string_fixture(op: CmpOp, nullable_on: Side) -> CmpFixture {
    let (lhs, rhs) = match nullable_on {
        Side::Left => (nullable_of(HirType::String), HirType::String),
        Side::Right => (HirType::String, nullable_of(HirType::String)),
    };
    mixed_cmp_fixture(lhs, rhs, HirType::String, op, ScalarSignedness::Signed)
}

/// `p0 == p1` over `f64` parameters in a function stamped `fp`.
fn float_equality_under(fp: FpMode) -> String {
    let ty = HirType::F64;
    let mut f = CmpFixture {
        lhs: param_of(&ty, 0),
        rhs: param_of(&ty, 1),
        params: vec![ty.clone(), ty.clone()],
        common: ty,
        op: CmpOp::Eq,
        signedness: ScalarSignedness::Signed,
    }
    .function();
    f.fp_mode = fp;
    verified_ir(f)
}

// ---------------------------------------------------------------------------
// Comparison lowering: `cmp`, `scalar_cmp`, `cmp_pointers`.
// ---------------------------------------------------------------------------

/// Every signed operator names its own predicate; the stamp is signed, so the
/// orderings are `s*`.
#[test]
fn test_cmp_signed_operators_each_emit_their_own_predicate() {
    let table = [
        (CmpOp::Eq, "icmp eq i32 "),
        (CmpOp::NotEq, "icmp ne i32 "),
        (CmpOp::Less, "icmp slt i32 "),
        (CmpOp::LessEq, "icmp sle i32 "),
        (CmpOp::Greater, "icmp sgt i32 "),
        (CmpOp::GreaterEq, "icmp sge i32 "),
    ];
    for (op, expected) in table {
        let ir = cmp_ir(HirType::I32, op, ScalarSignedness::Signed);
        assert!(
            ir.contains(expected),
            "expected `{expected}`; IR was:\n{ir}"
        );
    }
}

/// An unsigned stamp turns each ordering into its `u*` twin, while equality
/// stays the one signedness-free predicate.
#[test]
fn test_cmp_unsigned_operators_each_emit_their_own_predicate() {
    let table = [
        (CmpOp::Eq, "icmp eq i32 "),
        (CmpOp::NotEq, "icmp ne i32 "),
        (CmpOp::Less, "icmp ult i32 "),
        (CmpOp::LessEq, "icmp ule i32 "),
        (CmpOp::Greater, "icmp ugt i32 "),
        (CmpOp::GreaterEq, "icmp uge i32 "),
    ];
    for (op, expected) in table {
        let ir = cmp_ir(HirType::U32, op, ScalarSignedness::Unsigned);
        assert!(
            ir.contains(expected),
            "expected `{expected}`; IR was:\n{ir}"
        );
    }
}

/// Whether `ir` compares two doubles by `predicate`. The fast-math flags the
/// function's mode adds sit between the opcode and the predicate, so the two
/// are matched apart.
fn compares_doubles_by(ir: &str, predicate: &str) -> bool {
    let operands = format!(" {predicate} double ");
    ir.lines()
        .any(|line| line.contains(" = fcmp ") && line.contains(&operands))
}

/// Float operators are ordered except `!=`, so a NaN operand answers each of
/// them the way IEEE-754 requires.
#[test]
fn test_cmp_float_operators_each_emit_their_own_predicate() {
    let table = [
        (CmpOp::Eq, "oeq"),
        (CmpOp::NotEq, "une"),
        (CmpOp::Less, "olt"),
        (CmpOp::LessEq, "ole"),
        (CmpOp::Greater, "ogt"),
        (CmpOp::GreaterEq, "oge"),
    ];
    for (op, predicate) in table {
        let ir = cmp_ir(HirType::F64, op, ScalarSignedness::Signed);
        assert!(
            compares_doubles_by(&ir, predicate),
            "expected an `fcmp {predicate}`; IR was:\n{ir}"
        );
    }
}

/// The function's fast-math mode reaches the `fcmp` itself; strict mode leaves
/// the compare bare, which is the control that makes the fast half meaningful.
#[test]
fn test_cmp_float_compare_carries_the_function_fast_math_mode() {
    let fast = float_equality_under(FpMode::Fast);
    assert!(fast.contains(" = fcmp fast oeq double "), "IR was:\n{fast}");
    let strict = float_equality_under(FpMode::Strict);
    assert!(strict.contains(" = fcmp oeq double "), "IR was:\n{strict}");
}

/// A narrow signed operand widens by sign extension to the stamped common type,
/// so the compare is a single-width `icmp` rather than a mixed-width one.
#[test]
fn test_cmp_narrow_signed_operand_is_sign_extended_to_the_common_type() {
    let ir = mixed_cmp_fixture(
        HirType::I32,
        HirType::I64,
        HirType::I64,
        CmpOp::Less,
        ScalarSignedness::Signed,
    )
    .ir();
    assert!(ir.contains(" = sext i32 "), "IR was:\n{ir}");
    assert!(ir.contains("icmp slt i64 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = zext "), "IR was:\n{ir}");
}

/// The unsigned twin: zero extension keeps a high-bit-set `u32` a large value
/// once widened, where sign extension would make it negative.
#[test]
fn test_cmp_narrow_unsigned_operand_is_zero_extended_to_the_common_type() {
    let ir = mixed_cmp_fixture(
        HirType::U32,
        HirType::U64,
        HirType::U64,
        CmpOp::Less,
        ScalarSignedness::Unsigned,
    )
    .ir();
    assert!(ir.contains(" = zext i32 "), "IR was:\n{ir}");
    assert!(ir.contains("icmp ult i64 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = sext "), "IR was:\n{ir}");
}

/// An integer compared against a float converts to the float by the integer's
/// own signedness: `sitofp` for a signed source, `uitofp` for an unsigned one.
#[test]
fn test_cmp_integer_against_float_converts_by_the_integer_signedness() {
    let signed = mixed_cmp_fixture(
        HirType::I32,
        HirType::F64,
        HirType::F64,
        CmpOp::Eq,
        ScalarSignedness::Signed,
    )
    .ir();
    assert!(signed.contains(" = sitofp i32 "), "IR was:\n{signed}");
    assert!(compares_doubles_by(&signed, "oeq"), "IR was:\n{signed}");
    let unsigned = mixed_cmp_fixture(
        HirType::U32,
        HirType::F64,
        HirType::F64,
        CmpOp::Eq,
        ScalarSignedness::Unsigned,
    )
    .ir();
    assert!(unsigned.contains(" = uitofp i32 "), "IR was:\n{unsigned}");
    assert!(!unsigned.contains(" = sitofp "), "IR was:\n{unsigned}");
}

/// Two pointers compare as pointers, `!=` included.
#[test]
fn test_cmp_pointers_not_equal_emits_ptr_icmp_ne() {
    let ptr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let ir = mixed_cmp_fixture(
        ptr_ty.clone(),
        ptr_ty.clone(),
        ptr_ty,
        CmpOp::NotEq,
        ScalarSignedness::Signed,
    )
    .ir();
    assert!(ir.contains("icmp ne ptr "), "IR was:\n{ir}");
    assert!(!ir.contains("ptrtoint"), "IR was:\n{ir}");
}

/// A pointer against an integer, on either side, is compared as machine words:
/// the pointer is reinterpreted, the integer stands, and no pointer `icmp`
/// appears.
#[test]
fn test_cmp_pointer_against_integer_compares_as_words_on_either_side() {
    let ptr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    for side in [Side::Left, Side::Right] {
        let pointer = param_of(&ptr_ty, 0);
        let word = typed(&HirType::I64, HirExprKind::IntLiteral(0));
        let (lhs, rhs) = match side {
            Side::Left => (pointer, word),
            Side::Right => (word, pointer),
        };
        let ir = CmpFixture {
            lhs,
            rhs,
            params: vec![ptr_ty.clone()],
            common: ptr_ty.clone(),
            op: CmpOp::Eq,
            signedness: ScalarSignedness::Signed,
        }
        .ir();
        assert!(ir.contains(" = ptrtoint ptr "), "IR was:\n{ir}");
        assert!(ir.contains("icmp eq i64 "), "IR was:\n{ir}");
        assert!(!ir.contains("icmp eq ptr"), "IR was:\n{ir}");
    }
}

/// An ordering over pointers is a sema/codegen drift, refused rather than
/// quietly lowered as equality.
#[test]
fn test_cmp_pointer_ordering_is_refused_as_an_internal_error() {
    let ptr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let null = null_literal();
    let errors = CmpFixture {
        lhs: param_of(&ptr_ty, 0),
        rhs: null,
        params: vec![ptr_ty.clone()],
        common: ptr_ty,
        op: CmpOp::Less,
        signedness: ScalarSignedness::Signed,
    }
    .refusals();
    assert!(
        refused_with(&errors, msg::CMP_POINTERS_ORDERED_UNSUPPORTED),
        "{errors:?}"
    );
}

// ---------------------------------------------------------------------------
// Tagged `T | null` comparison lowering.
// ---------------------------------------------------------------------------

/// `x == null` is the present flag negated, whichever side `null` is on, and
/// reads the flag alone: no payload extraction, no select.
#[test]
fn test_cmp_nullable_equal_null_tests_the_present_flag_negated() {
    for side in [Side::Left, Side::Right] {
        let ir = nullable_vs_null_ir(CmpOp::Eq, side);
        assert_eq!(
            count_lines(&ir, " = extractvalue { i1, i32 } "),
            1,
            "only the flag is read; IR was:\n{ir}"
        );
        assert!(ir.contains(" = xor i1 "), "IR was:\n{ir}");
        assert!(!ir.contains(" = select "), "IR was:\n{ir}");
    }
}

/// `x != null` is the present flag itself, with no negation.
#[test]
fn test_cmp_nullable_not_equal_null_returns_the_present_flag() {
    for side in [Side::Left, Side::Right] {
        let ir = nullable_vs_null_ir(CmpOp::NotEq, side);
        assert_eq!(
            count_lines(&ir, " = extractvalue { i1, i32 } "),
            1,
            "IR was:\n{ir}"
        );
        assert!(!ir.contains(" = xor i1 "), "IR was:\n{ir}");
        assert!(!ir.contains(" = select "), "IR was:\n{ir}");
    }
}

/// `null` satisfies no ordering, so each of the four answers a constant `false`
/// and compares nothing.
#[test]
fn test_cmp_nullable_ordering_against_null_is_constant_false() {
    let orderings = [CmpOp::Less, CmpOp::LessEq, CmpOp::Greater, CmpOp::GreaterEq];
    for op in orderings {
        let ir = nullable_vs_null_ir(op, Side::Right);
        assert!(ir.contains("ret i1 false"), "IR was:\n{ir}");
        assert!(!ir.contains(" = icmp "), "IR was:\n{ir}");
    }
}

/// Against a concrete value, an absent nullable is unequal: the select falls
/// back to `false` for `==`.
#[test]
fn test_cmp_nullable_equal_value_selects_false_on_the_absent_side() {
    let ir = nullable_vs_value_ir(HirType::I32, CmpOp::Eq, ScalarSignedness::Signed);
    assert_eq!(
        count_lines(&ir, " = extractvalue { i1, i32 } "),
        2,
        "flag and payload are both read; IR was:\n{ir}"
    );
    assert!(ir.contains("icmp eq i32 "), "IR was:\n{ir}");
    assert!(
        has_instruction_ending(&ir, "select i1", "i1 false"),
        "IR was:\n{ir}"
    );
}

/// For `!=` the absent side is the one that differs, so the fallback is `true`.
#[test]
fn test_cmp_nullable_not_equal_value_selects_true_on_the_absent_side() {
    let ir = nullable_vs_value_ir(HirType::I32, CmpOp::NotEq, ScalarSignedness::Signed);
    assert!(ir.contains("icmp ne i32 "), "IR was:\n{ir}");
    assert!(
        has_instruction_ending(&ir, "select i1", "i1 true"),
        "IR was:\n{ir}"
    );
}

/// The payload ordering reads the node's signedness stamp, the same way a plain
/// compare does.
#[test]
fn test_cmp_nullable_ordering_payload_follows_the_stamp() {
    let signed = nullable_vs_value_ir(HirType::I32, CmpOp::Less, ScalarSignedness::Signed);
    assert!(signed.contains("icmp slt i32 "), "IR was:\n{signed}");
    let unsigned = nullable_vs_value_ir(HirType::U32, CmpOp::Less, ScalarSignedness::Unsigned);
    assert!(unsigned.contains("icmp ult i32 "), "IR was:\n{unsigned}");
    assert!(
        has_instruction_ending(&unsigned, "select i1", "i1 false"),
        "an absent operand satisfies no ordering; IR was:\n{unsigned}"
    );
}

/// Two nullables fold both flags into the payload compare: both present
/// compares the payloads, both absent is equal, exactly one present differs.
/// `==` and `!=` swap the two constant arms of the one-sided select.
#[test]
fn test_cmp_two_nullables_fold_the_absent_cases_per_operator() {
    let ty = nullable_of(HirType::I32);
    let expected_arms = [
        (CmpOp::Eq, "i1 true, i1 false"),
        (CmpOp::NotEq, "i1 false, i1 true"),
    ];
    for (op, arms) in expected_arms {
        let ir = mixed_cmp_fixture(
            ty.clone(),
            ty.clone(),
            HirType::I32,
            op,
            ScalarSignedness::Signed,
        )
        .ir();
        assert_eq!(
            count_lines(&ir, " = extractvalue { i1, i32 } "),
            4,
            "two flags and two payloads; IR was:\n{ir}"
        );
        assert_eq!(count_lines(&ir, " = and i1 "), 1, "IR was:\n{ir}");
        assert_eq!(count_lines(&ir, " = or i1 "), 1, "IR was:\n{ir}");
        assert_eq!(count_lines(&ir, " = select i1 "), 2, "IR was:\n{ir}");
        assert!(
            ir.lines()
                .any(|line| line.contains(" = select i1 ") && line.contains(arms)),
            "expected a select with arms `{arms}`; IR was:\n{ir}"
        );
    }
}

// ---------------------------------------------------------------------------
// String-content comparison lowering.
// ---------------------------------------------------------------------------

/// `==` uses the content call's answer directly and `!=` negates it.
#[test]
fn test_cmp_string_equality_negates_the_content_call_only_for_not_equal() {
    let equal = mixed_cmp_fixture(
        HirType::String,
        HirType::String,
        HirType::String,
        CmpOp::Eq,
        ScalarSignedness::Signed,
    )
    .ir();
    assert!(!equal.contains(" = xor i1 "), "IR was:\n{equal}");
    let not_equal = mixed_cmp_fixture(
        HirType::String,
        HirType::String,
        HirType::String,
        CmpOp::NotEq,
        ScalarSignedness::Signed,
    )
    .ir();
    assert!(not_equal.contains("stringEquals"), "IR was:\n{not_equal}");
    assert!(not_equal.contains(" = xor i1 "), "IR was:\n{not_equal}");
}

/// An ordering over strings is a sema/codegen drift, refused as an internal
/// error.
#[test]
fn test_cmp_string_ordering_is_refused_as_an_internal_error() {
    let errors = mixed_cmp_fixture(
        HirType::String,
        HirType::String,
        HirType::String,
        CmpOp::Less,
        ScalarSignedness::Signed,
    )
    .refusals();
    assert!(
        refused_with(&errors, msg::CMP_STRINGS_ORDERED_UNSUPPORTED),
        "{errors:?}"
    );
}

/// A nullable string against a string, on either side, runs the content call
/// inside a block entered only when the nullable is present, and merges `false`
/// from the absent edge: `__stringEquals` dereferences both operands.
#[test]
fn test_cmp_nullable_string_equal_guards_the_content_call_behind_a_present_check() {
    for side in [Side::Left, Side::Right] {
        let ir = nullable_string_fixture(CmpOp::Eq, side).ir();
        let work = ir.find("nullable.streq:").expect("the guarded work block");
        let call = ir.find(" = call ").expect("the content call");
        let merge = ir.find("nullable.streq.merge:").expect("the merge block");
        assert!(
            work < call && call < merge,
            "the call must sit between the guarded block and the merge; IR was:\n{ir}"
        );
        assert!(ir.contains("icmp ne ptr "), "IR was:\n{ir}");
        let phi = ir
            .lines()
            .find(|line| line.contains(" = phi i1 "))
            .expect("the merge phi");
        assert!(
            phi.contains("false"),
            "the absent edge must merge false: {phi}"
        );
        assert!(!ir.contains(" = xor i1 "), "IR was:\n{ir}");
    }
}

/// `!=` negates the guarded result once, after the merge.
#[test]
fn test_cmp_nullable_string_not_equal_negates_the_guarded_result() {
    let ir = nullable_string_fixture(CmpOp::NotEq, Side::Left).ir();
    let merge = ir.find("nullable.streq.merge:").expect("the merge block");
    let negation = ir.find(" = xor i1 ").expect("the negation");
    assert!(merge < negation, "IR was:\n{ir}");
    assert_eq!(count_lines(&ir, " = xor i1 "), 1, "IR was:\n{ir}");
}

/// `s == null` stays a pointer compare: no content call, which would
/// dereference the null the right side is.
#[test]
fn test_cmp_nullable_string_against_null_compares_pointers_without_a_content_call() {
    let ty = nullable_of(HirType::String);
    let ir = CmpFixture {
        lhs: param_of(&ty, 0),
        rhs: null_literal(),
        params: vec![ty.clone()],
        common: ty,
        op: CmpOp::Eq,
        signedness: ScalarSignedness::Signed,
    }
    .ir();
    assert!(ir.contains("icmp eq ptr "), "IR was:\n{ir}");
    assert!(!ir.contains("stringEquals"), "IR was:\n{ir}");
}

/// An ordering between a nullable string and a string is refused, not lowered
/// as the guarded equality.
#[test]
fn test_cmp_nullable_string_ordering_is_refused_rather_than_guarded() {
    let errors = nullable_string_fixture(CmpOp::Less, Side::Left).refusals();
    assert!(
        refused_with(&errors, msg::CMP_STRINGS_ORDERED_UNSUPPORTED),
        "{errors:?}"
    );
}

// ---------------------------------------------------------------------------
// Constant-divisor strength reduction.
// ---------------------------------------------------------------------------

/// The exponent of [`POW2_DIVISOR`]: `1 << POW2_EXPONENT == POW2_DIVISOR`.
const POW2_EXPONENT: u32 = 3;
/// The smallest divisor the shift sequence handles.
const SMALLEST_POW2_DIVISOR: i128 = 2;
/// Neither a power of two nor in `{-1, 0, 1}`, so it takes the magic multiply.
const MAGIC_DIVISOR: i128 = 7;
/// A negative power of two: no positive shift applies, so the magic multiply
/// handles it.
const NEGATIVE_POW2_DIVISOR: i128 = -8;
/// Bit width of `i32`.
const I32_WIDTH: u32 = 32;
/// Index of an `i64`'s sign bit, the shift amount of the sign-bit add.
const I64_SIGN_BIT: u32 = 63;
/// A `u8` power of two with the high bit set.
const U8_HIGH_BIT_DIVISOR: i128 = 128;
/// The exponent of [`U8_HIGH_BIT_DIVISOR`].
const U8_HIGH_BIT_EXPONENT: u32 = 7;
/// A `u64` power of two with the high bit set.
const U64_HIGH_BIT_DIVISOR: i128 = 1 << 63;
/// Upper bound of the divisor search for the correction-shaped magic constants.
const DIVISOR_SEARCH_LIMIT: i64 = 10_000;

/// The exponent constant must describe the shared power-of-two divisor.
const _: () = assert!(POW2_DIVISOR == 1 << POW2_EXPONENT);

/// Whether `d` is a positive power of two, the shape that lowers to shifts.
fn is_positive_power_of_two(d: i64) -> bool {
    d >= 1 && (d as u64).is_power_of_two()
}

/// A positive divisor whose magic constant needs no dividend correction.
fn positive_divisor_without_correction() -> i64 {
    (2..=DIVISOR_SEARCH_LIMIT)
        .find(|&d| {
            !is_positive_power_of_two(d) && strength_reduce::signed_magic_64(d).multiplier > 0
        })
        .expect("a positive divisor with a positive magic constant exists in the search range")
}

/// A positive divisor whose magic constant is negative, so the quotient adds the
/// dividend back.
fn positive_divisor_needing_add() -> i64 {
    (2..=DIVISOR_SEARCH_LIMIT)
        .find(|&d| {
            !is_positive_power_of_two(d) && strength_reduce::signed_magic_64(d).multiplier < 0
        })
        .expect("a positive divisor with a negative magic constant exists in the search range")
}

/// A negative divisor whose magic constant is positive, so the quotient
/// subtracts the dividend back.
fn negative_divisor_needing_sub() -> i64 {
    (2..=DIVISOR_SEARCH_LIMIT)
        .map(|d| -d)
        .find(|&d| strength_reduce::signed_magic_64(d).multiplier > 0)
        .expect("a negative divisor with a positive magic constant exists in the search range")
}

/// Signed `p0 <op> literal` over `ty`, no sema facts.
fn signed_const_div_ir(ty: HirType, op: ArithOp, divisor: i128) -> String {
    div_ir(
        ty,
        op,
        ScalarSignedness::Signed,
        None,
        HirExprKind::IntLiteral(divisor),
    )
}

/// Unsigned `p0 <op> literal` over `ty`, no sema facts.
fn unsigned_const_div_ir(ty: HirType, op: ArithOp, divisor: i128) -> String {
    div_ir(
        ty,
        op,
        ScalarSignedness::Unsigned,
        None,
        HirExprKind::IntLiteral(divisor),
    )
}

/// The sign-bias form shifts the sign mask right by `width - k` before adding,
/// so a negative dividend rounds toward zero; the final shift is by `k`.
#[test]
fn test_div_signed_power_of_two_biases_by_width_minus_exponent() {
    let ir = signed_const_div_ir(HirType::I32, ArithOp::Div, POW2_DIVISOR);
    let sign_mask_shift = (I32_WIDTH - 1).to_string();
    let bias_shift = (I32_WIDTH - POW2_EXPONENT).to_string();
    let quotient_shift = POW2_EXPONENT.to_string();
    assert!(
        has_instruction_ending(&ir, "ashr i32", &sign_mask_shift),
        "IR was:\n{ir}"
    );
    assert!(
        has_instruction_ending(&ir, "lshr i32", &bias_shift),
        "IR was:\n{ir}"
    );
    assert!(
        has_instruction_ending(&ir, "ashr i32", &quotient_shift),
        "IR was:\n{ir}"
    );
}

/// The smallest accepted power of two (`2`) is the boundary of the shift form:
/// shifts by `1` and by `width - 1`.
#[test]
fn test_div_signed_smallest_power_of_two_shifts_by_one() {
    let ir = signed_const_div_ir(HirType::I32, ArithOp::Div, SMALLEST_POW2_DIVISOR);
    assert!(
        has_instruction_ending(&ir, "ashr i32", "1"),
        "IR was:\n{ir}"
    );
    assert!(
        has_instruction_ending(&ir, "lshr i32", &(I32_WIDTH - 1).to_string()),
        "IR was:\n{ir}"
    );
    assert!(!ir.contains(" = sdiv "), "IR was:\n{ir}");
}

/// A signed remainder by a power of two is `l - (q << k)` over the biased
/// quotient, never a hardware `srem`.
#[test]
fn test_rem_signed_power_of_two_subtracts_the_shifted_quotient() {
    let ir = signed_const_div_ir(HirType::I32, ArithOp::Mod, POW2_DIVISOR);
    assert!(
        has_instruction_ending(&ir, "shl i32", &POW2_EXPONENT.to_string()),
        "IR was:\n{ir}"
    );
    assert!(ir.contains(" = sub i32 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = srem "), "IR was:\n{ir}");
}

/// A divisor of `1` reduces to nothing special: it keeps the plain `sdiv`, and
/// as a constant other than `0` and `-1` it needs no guard.
#[test]
fn test_div_signed_unit_divisor_keeps_a_bare_sdiv() {
    let ir = signed_const_div_ir(HirType::I32, ArithOp::Div, 1);
    assert!(ir.contains(" = sdiv i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("sdiv.guard"), "IR was:\n{ir}");
    assert!(!ir.contains(" = ashr "), "IR was:\n{ir}");
}

/// A divisor of `-1` is not reduced, and the dividend can still be `INT_MIN`,
/// so the overflow guard stays.
#[test]
fn test_div_signed_minus_one_divisor_keeps_the_overflow_guard() {
    let ir = signed_const_div_ir(HirType::I32, ArithOp::Div, -1);
    assert!(ir.contains(" = sdiv i32 "), "IR was:\n{ir}");
    assert!(ir.contains("sdiv.guard.panic"), "IR was:\n{ir}");
}

/// Only a power-of-two divisor reduces an unsigned division, so any other
/// constant stays a hardware `udiv`, guard-free because it is a non-zero
/// constant.
#[test]
fn test_div_unsigned_non_power_of_two_literal_stays_a_bare_udiv() {
    let ir = unsigned_const_div_ir(HirType::U32, ArithOp::Div, MAGIC_DIVISOR);
    assert!(ir.contains(" = udiv i32 "), "IR was:\n{ir}");
    assert!(!ir.contains("udiv.guard"), "IR was:\n{ir}");
    assert!(!ir.contains(" = mul i128 "), "IR was:\n{ir}");
}

/// A `u8` divisor of `128` is a power of two only when read unsigned; read as
/// the sign-extended `-128` it would fall out of the shift form into a `udiv`.
#[test]
fn test_div_unsigned_high_bit_u8_divisor_is_a_logical_shift() {
    let ir = unsigned_const_div_ir(HirType::U8, ArithOp::Div, U8_HIGH_BIT_DIVISOR);
    assert!(
        has_instruction_ending(&ir, "lshr i8", &U8_HIGH_BIT_EXPONENT.to_string()),
        "IR was:\n{ir}"
    );
    assert!(!ir.contains(" = udiv "), "IR was:\n{ir}");
}

/// The same reading at the widest width: `2^63` shifts by `63`.
#[test]
fn test_div_unsigned_high_bit_u64_divisor_is_a_logical_shift() {
    let ir = unsigned_const_div_ir(HirType::U64, ArithOp::Div, U64_HIGH_BIT_DIVISOR);
    assert!(
        has_instruction_ending(&ir, "lshr i64", &I64_SIGN_BIT.to_string()),
        "IR was:\n{ir}"
    );
    assert!(!ir.contains(" = udiv "), "IR was:\n{ir}");
}

/// An unsigned remainder by `2^k` masks with `2^k - 1`.
#[test]
fn test_rem_unsigned_power_of_two_masks_with_divisor_minus_one() {
    let ir = unsigned_const_div_ir(HirType::U32, ArithOp::Mod, POW2_DIVISOR);
    let mask = (POW2_DIVISOR - 1).to_string();
    assert!(
        has_instruction_ending(&ir, "and i32", &mask),
        "IR was:\n{ir}"
    );
}

/// A narrow signed dividend sign-extends to `i64`, takes the 64-bit magic
/// multiply, and the quotient truncates back to its own width.
#[test]
fn test_div_signed_magic_narrow_widths_round_trip_through_i64() {
    let widths = [
        (HirType::I8, "i8"),
        (HirType::I16, "i16"),
        (HirType::I32, "i32"),
    ];
    for (ty, llvm) in widths {
        let ir = signed_const_div_ir(ty, ArithOp::Div, MAGIC_DIVISOR);
        assert!(ir.contains(&format!(" = sext {llvm} ")), "IR was:\n{ir}");
        assert!(ir.contains(" = mul i128 "), "IR was:\n{ir}");
        let narrows_back = ir.lines().any(|line| {
            line.contains(" = trunc i64 ") && line.trim_end().ends_with(&format!(" to {llvm}"))
        });
        assert!(narrows_back, "IR was:\n{ir}");
        assert!(!ir.contains(" = sdiv "), "IR was:\n{ir}");
    }
}

/// An `i64` dividend takes the magic multiply as it stands: no extension to
/// `i64`, no truncation back, and the sign-bit add shifts by `63`.
#[test]
fn test_div_signed_magic_i64_needs_no_narrowing() {
    let ir = signed_const_div_ir(HirType::I64, ArithOp::Div, MAGIC_DIVISOR);
    assert!(ir.contains(" = mul i128 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = trunc i64 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = sext i32 "), "IR was:\n{ir}");
    assert!(
        has_instruction_ending(&ir, "lshr i64", &I64_SIGN_BIT.to_string()),
        "IR was:\n{ir}"
    );
    assert!(!ir.contains(" = sdiv "), "IR was:\n{ir}");
}

/// A negative power of two is not a positive shift: it goes through the magic
/// multiply and emits no arithmetic shift of the dividend by the exponent.
#[test]
fn test_div_signed_negative_power_of_two_takes_the_magic_multiply() {
    let ir = signed_const_div_ir(HirType::I32, ArithOp::Div, NEGATIVE_POW2_DIVISOR);
    assert!(ir.contains(" = mul i128 "), "IR was:\n{ir}");
    assert!(
        !has_instruction_ending(&ir, "ashr i32", &POW2_EXPONENT.to_string()),
        "IR was:\n{ir}"
    );
}

/// The quotient needs no multiply; the remainder adds one (`l - q * d`) and the
/// subtraction that closes it.
#[test]
fn test_div_signed_magic_remainder_adds_one_multiply_over_the_quotient() {
    let divisor = i128::from(positive_divisor_without_correction());
    let quotient = signed_const_div_ir(HirType::I64, ArithOp::Div, divisor);
    assert_eq!(
        count_lines(&quotient, " = mul i64 "),
        0,
        "IR was:\n{quotient}"
    );
    assert_eq!(
        count_lines(&quotient, " = sub i64 "),
        0,
        "IR was:\n{quotient}"
    );
    let remainder = signed_const_div_ir(HirType::I64, ArithOp::Mod, divisor);
    assert_eq!(
        count_lines(&remainder, " = mul i64 "),
        1,
        "IR was:\n{remainder}"
    );
    assert_eq!(
        count_lines(&remainder, " = sub i64 "),
        1,
        "IR was:\n{remainder}"
    );
}

/// A positive divisor whose magic constant is positive adds only the sign bit.
#[test]
fn test_div_signed_magic_without_correction_adds_only_the_sign_bit() {
    let divisor = i128::from(positive_divisor_without_correction());
    let ir = signed_const_div_ir(HirType::I64, ArithOp::Div, divisor);
    assert_eq!(count_lines(&ir, " = add i64 "), 1, "IR was:\n{ir}");
    assert_eq!(count_lines(&ir, " = sub i64 "), 0, "IR was:\n{ir}");
}

/// A positive divisor with a negative magic constant adds the dividend back
/// before the shift: one more `add` than the uncorrected shape.
#[test]
fn test_div_signed_magic_negative_constant_adds_the_dividend_back() {
    let divisor = i128::from(positive_divisor_needing_add());
    let ir = signed_const_div_ir(HirType::I64, ArithOp::Div, divisor);
    assert_eq!(count_lines(&ir, " = add i64 "), 2, "IR was:\n{ir}");
    assert_eq!(count_lines(&ir, " = sub i64 "), 0, "IR was:\n{ir}");
}

/// A negative divisor with a positive magic constant subtracts the dividend.
#[test]
fn test_div_signed_magic_positive_constant_for_negative_divisor_subtracts_the_dividend() {
    let divisor = i128::from(negative_divisor_needing_sub());
    let ir = signed_const_div_ir(HirType::I64, ArithOp::Div, divisor);
    assert_eq!(count_lines(&ir, " = add i64 "), 1, "IR was:\n{ir}");
    assert_eq!(count_lines(&ir, " = sub i64 "), 1, "IR was:\n{ir}");
}

// ---------------------------------------------------------------------------
// Loop-invariant runtime-divisor magic multiply.
// ---------------------------------------------------------------------------

/// Codegen options that allow the runtime magic multiply at `level`.
fn magic_options(level: OptLevel) -> CodegenOptions {
    CodegenOptions {
        opt_level: level,
        runtime_div_magic_ok: true,
        ..Default::default()
    }
}

/// What sema stamps on a divisor that is loop-invariant.
fn invariant_facts() -> DivFacts {
    DivFacts {
        guard: Stamped::conservative(DivGuard::MagicMultiplyInvariant),
        ..Default::default()
    }
}

/// Signed `p0 <op> p1` over `i64` parameters under `facts` and `opts`.
fn runtime_div_ir(op: ArithOp, facts: Option<DivFacts>, opts: CodegenOptions) -> String {
    div_ir_with(
        HirType::I64,
        op,
        ScalarSignedness::Signed,
        facts,
        HirExprKind::Param(ParamId::new(1)),
        opts,
    )
}

/// The call to the runtime's magic helper, as the IR spells it.
fn magic_call() -> String {
    format!("@{}", symbol::SDIV_MAGIC)
}

/// A stamped loop-invariant `i64` divisor reaches the helper at the levels that
/// hoist its prep, and the two arms meet in a `phi`.
#[test]
fn test_magic_div_invariant_divisor_calls_the_helper_at_optimising_levels() {
    for level in [OptLevel::O2, OptLevel::O3] {
        let ir = runtime_div_ir(ArithOp::Div, Some(invariant_facts()), magic_options(level));
        assert!(ir.contains(&magic_call()), "IR was:\n{ir}");
        assert!(ir.contains(" = phi i64 "), "IR was:\n{ir}");
    }
}

/// Below `-O2` there is no pass to hoist the prep, so the hardware division
/// stays; the `sdiv` assertion keeps the check from passing on an empty body.
#[test]
fn test_magic_div_is_off_below_the_optimising_levels() {
    let levels = [OptLevel::O0, OptLevel::O1, OptLevel::Os, OptLevel::Oz];
    for level in levels {
        let ir = runtime_div_ir(ArithOp::Div, Some(invariant_facts()), magic_options(level));
        assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
        assert!(ir.contains(" = sdiv i64 "), "IR was:\n{ir}");
    }
}

/// A target whose ABI cannot take the helper keeps the hardware division even at
/// the top level.
#[test]
fn test_magic_div_is_off_when_the_target_abi_refuses_the_helper() {
    let opts = CodegenOptions {
        opt_level: OptLevel::O3,
        runtime_div_magic_ok: false,
        ..Default::default()
    };
    let ir = runtime_div_ir(ArithOp::Div, Some(invariant_facts()), opts);
    assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
    assert!(ir.contains("sdiv.guard.panic"), "IR was:\n{ir}");
}

/// Only the invariance stamp licenses the rewrite: an unstamped division and one
/// stamped for a different reason both keep the hardware instruction.
#[test]
fn test_magic_div_needs_the_invariance_stamp() {
    let other_stamp = DivFacts {
        guard: Stamped::conservative(DivGuard::ProvenPositiveDivisor),
        ..Default::default()
    };
    for facts in [None, Some(DivFacts::default()), Some(other_stamp)] {
        let ir = runtime_div_ir(ArithOp::Div, facts, magic_options(OptLevel::O2));
        assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
        assert!(ir.contains(" = sdiv i64 "), "IR was:\n{ir}");
    }
}

/// The small-divisor arm is the ordinary guarded division, so `0` and `-1` keep
/// their trap: the rewrite never removes the guard from the arm that needs it.
#[test]
fn test_magic_div_small_divisor_arm_keeps_the_guarded_division() {
    let quotient = runtime_div_ir(
        ArithOp::Div,
        Some(invariant_facts()),
        magic_options(OptLevel::O2),
    );
    assert!(quotient.contains(" = sdiv i64 "), "IR was:\n{quotient}");
    assert!(quotient.contains("sdiv.guard.panic"), "IR was:\n{quotient}");
    let remainder = runtime_div_ir(
        ArithOp::Mod,
        Some(invariant_facts()),
        magic_options(OptLevel::O2),
    );
    assert!(remainder.contains(&magic_call()), "IR was:\n{remainder}");
    assert!(remainder.contains(" = srem i64 "), "IR was:\n{remainder}");
}

/// The rewrite is for `i64` alone: the same stamp on an `i32` keeps the
/// hardware division.
#[test]
fn test_magic_div_is_off_for_a_non_i64_divisor() {
    let ir = div_ir_with(
        HirType::I32,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(invariant_facts()),
        HirExprKind::Param(ParamId::new(1)),
        magic_options(OptLevel::O2),
    );
    assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
    assert!(ir.contains(" = sdiv i32 "), "IR was:\n{ir}");
}

/// A constant divisor is lowered at compile time instead, whatever the stamp.
#[test]
fn test_magic_div_leaves_a_constant_divisor_to_the_compile_time_path() {
    let ir = div_ir_with(
        HirType::I64,
        ArithOp::Div,
        ScalarSignedness::Signed,
        Some(invariant_facts()),
        HirExprKind::IntLiteral(MAGIC_DIVISOR),
        magic_options(OptLevel::O2),
    );
    assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
    assert!(ir.contains(" = mul i128 "), "IR was:\n{ir}");
}

/// Both operands proven non-negative select `udiv`, whose guard the magic
/// branch would contradict, so the rewrite steps aside.
#[test]
fn test_magic_div_is_off_when_both_operands_are_proven_non_negative() {
    let facts = DivFacts {
        lhs_range: proven_range(0, PROVEN_HI),
        rhs_range: proven_range(0, PROVEN_HI),
        ..invariant_facts()
    };
    let ir = runtime_div_ir(ArithOp::Div, Some(facts), magic_options(OptLevel::O2));
    assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
    assert!(ir.contains(" = udiv i64 "), "IR was:\n{ir}");
}

/// A dividend proven non-negative over an unproven divisor stays signed and
/// keeps the rewrite.
#[test]
fn test_magic_div_stays_on_when_only_the_dividend_is_proven_non_negative() {
    let facts = DivFacts {
        lhs_range: proven_range(0, PROVEN_HI),
        ..invariant_facts()
    };
    let ir = runtime_div_ir(ArithOp::Div, Some(facts), magic_options(OptLevel::O2));
    assert!(ir.contains(&magic_call()), "IR was:\n{ir}");
}

/// An unsigned stamp lowers to `udiv`, so the signed magic multiply does not
/// apply even on an `i64`-typed node.
#[test]
fn test_magic_div_is_off_for_an_unsigned_stamp() {
    let ir = div_ir_with(
        HirType::I64,
        ArithOp::Div,
        ScalarSignedness::Unsigned,
        Some(invariant_facts()),
        HirExprKind::Param(ParamId::new(1)),
        magic_options(OptLevel::O2),
    );
    assert!(!ir.contains(&magic_call()), "IR was:\n{ir}");
    assert!(ir.contains(" = udiv i64 "), "IR was:\n{ir}");
}

/// The divisor-value unswitch: `|d| >= 2` is `d < -1 || d > 1`, a branch with
/// the magic arm, the small arm and a join.
#[test]
fn test_magic_div_unswitches_on_the_divisor_magnitude() {
    let ir = runtime_div_ir(
        ArithOp::Div,
        Some(invariant_facts()),
        magic_options(OptLevel::O2),
    );
    assert!(
        has_instruction_ending(&ir, "icmp slt i64", "-1"),
        "IR was:\n{ir}"
    );
    assert!(
        has_instruction_ending(&ir, "icmp sgt i64", "1"),
        "IR was:\n{ir}"
    );
    assert!(ir.contains(" = or i1 "), "IR was:\n{ir}");
    let blocks = [
        labels::LL_MAGIC_BB,
        labels::LL_MAGIC_SMALL_BB,
        labels::LL_MAGIC_MERGE_BB,
    ];
    for block in blocks {
        assert!(
            ir.contains(&format!("{block}:")),
            "missing `{block}`; IR was:\n{ir}"
        );
    }
}

/// The helper's packed `aux` word is unpacked with the shared field layout: the
/// shift in the low field, `add + 1` in the next, the bias removed by one
/// subtraction.
#[test]
fn test_magic_div_unpacks_the_helper_result_with_the_shared_layout() {
    let ir = runtime_div_ir(
        ArithOp::Div,
        Some(invariant_facts()),
        magic_options(OptLevel::O2),
    );
    let field_mask = ((1u64 << SDIV_AUX_FIELD_BITS) - 1).to_string();
    let masks = ir
        .lines()
        .filter(|line| {
            line.contains(" = and i64 ") && line.trim_end().ends_with(&format!(", {field_mask}"))
        })
        .count();
    assert_eq!(masks, 2, "shift and add fields; IR was:\n{ir}");
    assert!(
        has_instruction_ending(&ir, "lshr i64", &SDIV_AUX_ADD_OFFSET_BITS.to_string()),
        "IR was:\n{ir}"
    );
    assert!(
        has_instruction_ending(&ir, "sub i64", &SDIV_AUX_ADD_BIAS.to_string()),
        "IR was:\n{ir}"
    );
    assert_eq!(
        count_lines(&ir, " = extractvalue { i64, i64 } "),
        2,
        "IR was:\n{ir}"
    );
}

/// The quotient multiplies the packed correction by the dividend once; the
/// remainder adds the `q * d` product of the shared tail.
#[test]
fn test_magic_div_remainder_adds_one_multiply_over_the_quotient() {
    let quotient = runtime_div_ir(
        ArithOp::Div,
        Some(invariant_facts()),
        magic_options(OptLevel::O2),
    );
    assert_eq!(
        count_lines(&quotient, " = mul i64 "),
        1,
        "IR was:\n{quotient}"
    );
    let remainder = runtime_div_ir(
        ArithOp::Mod,
        Some(invariant_facts()),
        magic_options(OptLevel::O2),
    );
    assert_eq!(
        count_lines(&remainder, " = mul i64 "),
        2,
        "IR was:\n{remainder}"
    );
}

// ---------------------------------------------------------------------------
// Bitwise and unary lowering (`ops/bit.rs`, `ops/unary.rs`).
// ---------------------------------------------------------------------------

/// A bitwise op over two parameters of differing widths.
struct BitFixture {
    lhs: HirType,
    rhs: HirType,
    result: HirType,
    op: BitOp,
    signedness: ScalarSignedness,
}

impl BitFixture {
    /// The verified IR of `p0 <op> p1`.
    fn ir(self) -> String {
        let bit = typed(
            &self.result,
            HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
                signedness: self.signedness,
                op: self.op,
                lhs: Box::new(param_of(&self.lhs, 0)),
                rhs: Box::new(param_of(&self.rhs, 1)),
            }),
        );
        verified_ir(returning(self.result, &[self.lhs, self.rhs], bit))
    }
}

/// A narrow signed left operand widens by sign extension, so `-1 | x` keeps a
/// full mask.
#[test]
fn test_bit_or_narrow_signed_lhs_is_sign_extended() {
    let ir = BitFixture {
        lhs: HirType::I32,
        rhs: HirType::I64,
        result: HirType::I64,
        op: BitOp::Or,
        signedness: ScalarSignedness::Signed,
    }
    .ir();
    assert!(ir.contains(" = sext i32 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = zext "), "IR was:\n{ir}");
}

/// The right operand widens by the same rule as the left.
#[test]
fn test_bit_xor_narrow_signed_rhs_is_sign_extended() {
    let ir = BitFixture {
        lhs: HirType::I64,
        rhs: HirType::I32,
        result: HirType::I64,
        op: BitOp::Xor,
        signedness: ScalarSignedness::Signed,
    }
    .ir();
    assert!(ir.contains(" = sext i32 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = zext "), "IR was:\n{ir}");
}

/// An unsigned narrow right operand zero-extends, or its top bit would flood
/// the high half the `|` then keeps.
#[test]
fn test_bit_or_narrow_unsigned_rhs_is_zero_extended() {
    let ir = BitFixture {
        lhs: HirType::U64,
        rhs: HirType::U32,
        result: HirType::U64,
        op: BitOp::Or,
        signedness: ScalarSignedness::Unsigned,
    }
    .ir();
    assert!(ir.contains(" = zext i32 "), "IR was:\n{ir}");
    assert!(!ir.contains(" = sext "), "IR was:\n{ir}");
}

/// Equal widths need no reconciliation, for the symmetric ops or for a shift
/// count.
#[test]
fn test_bit_equal_widths_emit_no_conversion() {
    let and = BitFixture {
        lhs: HirType::I32,
        rhs: HirType::I32,
        result: HirType::I32,
        op: BitOp::And,
        signedness: ScalarSignedness::Signed,
    }
    .ir();
    assert!(and.contains(" = and i32 "), "IR was:\n{and}");
    assert!(!and.contains(" = sext "), "IR was:\n{and}");
    assert!(!and.contains(" = zext "), "IR was:\n{and}");
    let shift = shift_over_two_params_ir(BitOp::Shl);
    assert!(shift.contains(" = shl i64 "), "IR was:\n{shift}");
    assert!(!shift.contains(" = zext "), "IR was:\n{shift}");
    assert!(!shift.contains(" = trunc "), "IR was:\n{shift}");
}

/// Every shift flavour zero-extends a narrower count, since a count is never
/// negative.
#[test]
fn test_bit_every_shift_zero_extends_a_narrower_count() {
    for op in [BitOp::Shl, BitOp::Shr, BitOp::Ushr] {
        let ir = shift_with_counts_ir(HirType::I64, HirType::I32, op);
        assert!(ir.contains(" = zext i32 "), "IR was:\n{ir}");
        assert!(!ir.contains(" = sext "), "IR was:\n{ir}");
    }
}

/// Negating a float carries the function's fast-math mode; strict mode leaves
/// the `fneg` bare.
#[test]
fn test_unary_negate_float_carries_the_function_fast_math_mode() {
    for (fp, expected) in [
        (FpMode::Fast, "fneg fast double "),
        (FpMode::Strict, "fneg double "),
    ] {
        let ty = HirType::F64;
        let neg = typed(
            &ty,
            HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::Neg,
                operand: Box::new(param_of(&ty, 0)),
            }),
        );
        let mut f = returning(ty.clone(), &[ty], neg);
        f.fp_mode = fp;
        let ir = verified_ir(f);
        assert!(
            ir.contains(expected),
            "expected `{expected}`; IR was:\n{ir}"
        );
    }
}
