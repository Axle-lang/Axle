//! Comparison op lowering: numeric `cmp` + dedicated pointer-pair
//! `cmp_pointers` path.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_common::abi::{stdlib_symbol, stdlib_text};
use axle_hir::{CmpOp, HirExpr, HirType, HirTypeDef};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::BasicValueEnum;
use inkwell::{AddressSpace, FloatPredicate, IntPredicate};

/// Module path of the pure-Axle `__stringEquals` helper, mangled the
/// same way `s.equals(t)` resolves it (`std/text/text`).
const STRING_TEXT_MODULE: &str = "std/text/text";

/// Lower a comparison. Always yields an `i1` (bool).
///
/// `unified_ty` is the sema-stamped common operand type — codegen
/// reads it directly instead of re-running the promotion rule.
pub(in crate::hir_codegen) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    unified_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l_raw = cg.lower_expr(lhs)?;
    let r_raw = cg.lower_expr(rhs)?;
    // String comparison is by content, not pointer identity: route to
    // the stdlib `__stringEquals` (the same native `s.equals(t)` uses).
    // Read off the sema-stamped `unified_ty` — for a monomorphised
    // `HashMap<string, V>` key compare, `body_subst` rewrites the
    // generic operand type to `String`, so this fires there too. Must
    // precede the pointer-pair shortcut below, which would otherwise
    // `icmp eq ptr` the two AxleString pointers.
    if matches!(unified_ty, HirType::String) {
        return cmp_strings(cg, op, l_raw, r_raw);
    }
    // Pointer↔pointer / pointer↔null comparison: skip the numeric
    // coercion path entirely (it assumes both operands are int /
    // float) and emit `icmp eq/ne` directly on the pointer pair via
    // `ptrtoint`. Triggered by `q == null` and `q1 == q2` once the
    // strict null discipline let the comparison through sema.
    if matches!(l_raw, BasicValueEnum::PointerValue(_))
        || matches!(r_raw, BasicValueEnum::PointerValue(_))
    {
        return cmp_pointers(cg, op, l_raw, r_raw);
    }
    // An enum value materialises in two shapes: a variant literal is
    // the bare `i32` tag, while a load from an enum-typed slot yields
    // the single-field `%T.<Enum>` wrapper struct. The comparison
    // consumes the tag, so when sema stamped the operands as an enum
    // (`unified_ty` — read, not re-derived), unwrap any struct-shaped
    // operand to its tag before the integer compare.
    let (l_raw, r_raw) = if is_user_enum(cg, unified_ty) {
        (unwrap_enum_tag(cg, l_raw)?, unwrap_enum_tag(cg, r_raw)?)
    } else {
        (l_raw, r_raw)
    };
    let common_ty = unified_ty.clone();
    let l = coerce_numeric(cg, l_raw, &common_ty)?;
    let r = coerce_numeric(cg, r_raw, &common_ty)?;
    if common_ty.is_float() {
        let pred = match op {
            CmpOp::Eq => FloatPredicate::OEQ,
            // Unordered: `NaN != x` is true (IEEE / Rust semantics).
            // `ONE` (ordered) would wrongly make `NaN != NaN` false.
            CmpOp::NotEq => FloatPredicate::UNE,
            CmpOp::Less => FloatPredicate::OLT,
            CmpOp::LessEq => FloatPredicate::OLE,
            CmpOp::Greater => FloatPredicate::OGT,
            CmpOp::GreaterEq => FloatPredicate::OGE,
        };
        let cmp_result = cg.mcg.builder.build_float_compare(
            pred,
            l.into_float_value(),
            r.into_float_value(),
            labels::LL_FCMP,
        )?;
        // Float compares accept fast-math flags too; stamp via the
        // underlying instruction.
        if let Some(inst) = cmp_result.as_instruction() {
            fast_math::apply_to_instruction(inst, cg.state.bindings.current_fp_mode);
        }
        Ok(cmp_result.into())
    } else {
        let pred = match op {
            CmpOp::Eq => IntPredicate::EQ,
            CmpOp::NotEq => IntPredicate::NE,
            CmpOp::Less => IntPredicate::SLT,
            CmpOp::LessEq => IntPredicate::SLE,
            CmpOp::Greater => IntPredicate::SGT,
            CmpOp::GreaterEq => IntPredicate::SGE,
        };
        Ok(cg
            .mcg
            .builder
            .build_int_compare(
                pred,
                l.into_int_value(),
                r.into_int_value(),
                labels::LL_ICMP,
            )?
            .into())
    }
}

/// `true` when the sema-stamped operand type is a user `enum`.
fn is_user_enum(cg: &ProgramCodegen<'_, '_>, ty: &HirType) -> bool {
    match ty {
        HirType::User(id) => matches!(cg.hir.type_def(*id), HirTypeDef::Enum { .. }),
        _ => false,
    }
}

/// Normalise an enum operand to its `i32` tag. A variant literal is
/// already the tag; a value loaded from an enum-typed slot is the
/// single-field `%T.<Enum>` wrapper struct, whose field 0 is the tag.
fn unwrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => {
            Ok(cg
                .mcg
                .builder
                .build_extract_value(sv, 0, labels::LL_ENUM_TAG)?)
        }
        other => Ok(other),
    }
}

/// Pointer comparison helper. `q == null`, `null != q`, and
/// `ptr_a == ptr_b` all route through here. We `ptrtoint i64` both
/// sides (well-defined under LLVM's pointer↔int rules for opaque
/// pointers) and emit a regular `icmp eq/ne`. Ordering ops are
/// rejected upstream — sema's `is_ordered` only accepts numeric /
/// char / unit, so a `<` between pointers can't reach this site.
fn cmp_pointers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let pred = match op {
        CmpOp::Eq => IntPredicate::EQ,
        CmpOp::NotEq => IntPredicate::NE,
        // Ordering on pointers is rejected by sema (`is_ordered`
        // only accepts numeric / char / unit). Reaching this arm
        // therefore signals a sema/codegen drift, and we fail loud
        // with `Internal` rather than silently coerce to `EQ` —
        // coercing would mask the upstream bug as a
        // wrong-but-not-crashing comparison.
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            return Err(internal_err(msg::CMP_POINTERS_ORDERED_UNSUPPORTED));
        }
    };
    let b = &cg.mcg.builder;
    // Fast path: when both operands are pointers, LLVM accepts `icmp eq ptr`
    // directly — no need to detour through ptrtoint + int icmp. Saves two
    // instructions per pointer comparison.
    if let (BasicValueEnum::PointerValue(lp), BasicValueEnum::PointerValue(rp)) = (l_raw, r_raw) {
        return Ok(b.build_int_compare(pred, lp, rp, labels::LL_ICMP)?.into());
    }
    let i64_ty = cg.context.i64_type();
    let li = match l_raw {
        BasicValueEnum::PointerValue(p) => b.build_ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => other.into_int_value(),
    };
    let ri = match r_raw {
        BasicValueEnum::PointerValue(p) => b.build_ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => other.into_int_value(),
    };
    Ok(b.build_int_compare(pred, li, ri, labels::LL_ICMP)?.into())
}

/// Content equality for `string == string` / `string != string`.
/// Calls the pure-Axle `__stringEquals(a, b) : bool` and negates the
/// `i1` result for `!=`. Both operands are AxleString pointers.
fn cmp_strings<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(STRING_TEXT_MODULE, stdlib_text::STRING_EQUALS);
    let bool_ty = cg.context.bool_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let fn_ty = bool_ty.fn_type(
        &[
            BasicMetadataTypeEnum::PointerType(ptr_ty),
            BasicMetadataTypeEnum::PointerType(ptr_ty),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(&symbol, fn_ty);
    let site = cg
        .mcg
        .builder
        .build_call(func, &[l_raw.into(), r_raw.into()], labels::LL_NOOP)?;
    let eq = cg
        .call_basic_value(site, msg::STRING_EQ_NATIVE_NO_VALUE.to_string())?
        .into_int_value();
    match op {
        CmpOp::Eq => Ok(eq.into()),
        CmpOp::NotEq => Ok(cg.mcg.builder.build_not(eq, labels::LL_LNOT)?.into()),
        // Ordering on strings is rejected by sema (`is_ordered`).
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            Err(internal_err(msg::CMP_STRINGS_ORDERED_UNSUPPORTED))
        }
    }
}
