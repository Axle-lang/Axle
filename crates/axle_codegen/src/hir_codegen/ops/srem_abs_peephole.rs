//! `let v = e % c; if (v < 0) v = -v;` → `let v = abs(e % c);`
//!
//! The pattern shows up everywhere LCG-style PRNGs feed an array
//! index: `state % N` produces a signed value that the source then
//! folds back into `[0, N)` via the explicit if-branch. At -O0 each
//! iteration emits `srem` + `icmp slt 0` + `br` + `sub 0, v` +
//! `store` — five instructions when one `@llvm.abs.iN` would do.
//!
//! This peephole runs in the regular [`lower_block`] walk, peeking
//! at the next statement after a `VariableDecl` / `Assign` whose
//! init/value is a `Mod`. When the next statement matches the
//! abs-shaped if exactly, we lower the modulo, call `@llvm.abs`,
//! bind/store the result, and skip the if. On a shape miss we
//! return zero and the caller falls through to the canonical
//! per-stmt lowering — no IR is emitted on the miss path.
//!
//! Soundness invariants:
//!   * The induction variable's HIR type must be a signed integer
//!     (`i8 / i16 / i32 / i64`). Unsigned and floating-point modulo
//!     don't share the abs semantics.
//!   * The LLVM `@llvm.abs.iN` intrinsic is invoked with the
//!     `is_int_min_poison = false` flag, matching the source's
//!     behaviour: `srem(x, c)` for `c > 0` is in `[-(|c|-1), |c|-1]`,
//!     which never reaches `INT_MIN`. The poison flag would only
//!     matter if the dividend itself were `INT_MIN` and the divisor
//!     were 1, which is impossible here.
//!   * The negation form is matched as either `0 - v` (`Sub` with
//!     a `0` literal LHS) or `-v` (`Unary::Neg`) — sema is allowed
//!     to lower the source either way and the peephole accepts both.
//!   * The if must have neither an `else` nor an `else if` — adding
//!     either changes the semantics (an `else` branch could write a
//!     different value to `v`).

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::labels;

/// Width-keyed `@llvm.abs` intrinsic names. Centralised here so the
/// `match` in [`call_llvm_abs`] reads as a lookup table rather than a
/// pile of string literals — adding a new width is one line per arm.
const INTR_ABS_I8: &str = "llvm.abs.i8";
const INTR_ABS_I16: &str = "llvm.abs.i16";
const INTR_ABS_I32: &str = "llvm.abs.i32";
const INTR_ABS_I64: &str = "llvm.abs.i64";
use axle_hir::{
    ArithOp, CmpOp, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirIfStmt, HirLValue, HirStmt,
    HirStmtKind, HirType, HirUnaryExpr, HirVariableDecl, LocalId, UnaryOp,
};
use inkwell::values::{BasicValueEnum, IntValue};

/// Try to lower a `[stmt_decl_or_assign, stmt_if_abs]` pair as a
/// single `@llvm.abs.iN` call. Returns the number of statements
/// consumed (0 = miss, 2 = match + lowered).
pub(in crate::hir_codegen) fn try_lower_pair<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    rest: &[HirStmt],
) -> Result<usize, CodegenError> {
    if rest.len() < 2 {
        return Ok(0);
    }
    let Some(intro) = match_abs_intro(&rest[0]) else {
        return Ok(0);
    };
    if !match_abs_if(&rest[1], intro.local) {
        return Ok(0);
    }
    if !is_supported_signed_int(intro.ty) {
        return Ok(0);
    }
    // Soundness gate: only apply when the divisor is a *positive*
    // integer literal. The doc-comment's bound argument
    // (`srem(x, c)` ∈ `[-(|c|-1), |c|-1]`, never INT_MIN) only holds
    // when c > 0; for c == 0 srem is UB (sema rejects the literal
    // case but a non-literal divisor can still be 0 at runtime), and
    // for c == INT_MIN the bound's magnitude reaches INT_MIN+1 which
    // is fine but the source's sign-flip on `-INT_MAX` then wraps —
    // still soundness-bounded but the peephole stops being a clear
    // perf win. Restrict to literal positive c, which is the only
    // pattern realistic source code emits anyway (LCG modulus).
    if !is_positive_int_literal(intro.divisor) {
        return Ok(0);
    }
    lower_abs_intro(cg, &intro)?;
    Ok(2)
}

/// First half of the matched pattern — both `let v = e % c` and
/// `v = e % c` reduce to the same fields once the surface form is
/// stripped: a target local, the modulo dividend, the modulo
/// divisor, the result HIR type, and a tag distinguishing the two
/// shapes (only used for the lowering dispatch below).
struct AbsIntro<'h> {
    /// Target local id — must match the if-condition's compared
    /// local for the pattern to be sound.
    local: LocalId,
    /// HIR type of the local. Must be a signed integer for the
    /// `@llvm.abs.iN` intrinsic to apply.
    ty: &'h HirType,
    /// Dividend of the modulo (left operand of `%`).
    dividend: &'h HirExpr,
    /// Divisor of the modulo (right operand of `%`).
    divisor: &'h HirExpr,
    /// `true` when the introducing statement is a `VariableDecl`
    /// (we need to allocate / bind the local), `false` when it is
    /// an `Assign` (the local is already bound).
    is_decl: bool,
    /// Variable name for `VariableDecl` lowering. Empty for
    /// `Assign`.
    name: &'h str,
}

/// Match the introducing statement: `let v : T = e % c` or
/// `v = e % c`. Returns the unpacked fields when the shape matches,
/// `None` otherwise.
fn match_abs_intro(stmt: &HirStmt) -> Option<AbsIntro<'_>> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name,
            ty,
            init: Some(init),
            ..
        }) => {
            let (dividend, divisor) = match_mod_binary(init)?;
            Some(AbsIntro {
                local: *local,
                ty,
                dividend,
                divisor,
                is_decl: true,
                name: name.as_str(),
            })
        }
        HirStmtKind::Expression(expr) => match &expr.kind {
            HirExprKind::Assign(HirAssignExpr { target, value }) => {
                let local = match target {
                    HirLValue::Local(id) => *id,
                    _ => return None,
                };
                let (dividend, divisor) = match_mod_binary(value)?;
                Some(AbsIntro {
                    local,
                    ty: &expr.ty,
                    dividend,
                    divisor,
                    is_decl: false,
                    name: "",
                })
            }
            _ => None,
        },
        _ => None,
    }
}

/// Match an `ArithBinary { op: Mod, .. }` payload. Returns the
/// `(dividend, divisor)` operands by reference so the caller can
/// re-lower them without cloning the HIR.
fn match_mod_binary(expr: &HirExpr) -> Option<(&HirExpr, &HirExpr)> {
    match &expr.kind {
        HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Mod => Some((&ab.lhs, &ab.rhs)),
        _ => None,
    }
}

/// Match the abs-shaped `if`:
///   `if (v < 0) { v = 0 - v; }`  or
///   `if (v < 0) { v = -v; }`
/// where `v` is the same local as the introducing statement.
/// No `else`, no `else if`, then-block must hold a single
/// `Expression(Assign(...))` and nothing else.
fn match_abs_if(stmt: &HirStmt, target: LocalId) -> bool {
    let HirStmtKind::If(HirIfStmt {
        condition,
        then_block,
        else_block,
        else_if,
    }) = &stmt.kind
    else {
        return false;
    };
    if else_block.is_some() || else_if.is_some() {
        return false;
    }
    if !is_local_lt_zero(condition, target) {
        return false;
    }
    is_solo_negation_assign(then_block, target)
}

/// `true` iff `expr` is `Local(target) < IntLiteral(0)`.
fn is_local_lt_zero(expr: &HirExpr, target: LocalId) -> bool {
    match &expr.kind {
        HirExprKind::CmpBinary(cb) if cb.op == CmpOp::Less => {
            is_local_with_id(&cb.lhs, target) && is_int_literal_zero(&cb.rhs)
        }
        _ => false,
    }
}

/// `true` iff `block` contains exactly one
/// `Assign(Local(target), Negate(Local(target)))` shape — either as
/// the body's lone `Expression` statement or as a trailing
/// expression with no statements. Sema's HIR-builder may produce
/// either shape from the source `{ v = 0 - v; }`: the trailing
/// semicolon may or may not be retained as an `Expression` stmt.
/// Both forms have identical observable behaviour (the assign's
/// produced value is unused), so the peephole accepts both.
fn is_solo_negation_assign(block: &HirBlock, target: LocalId) -> bool {
    let assign_expr = match (block.stmts.as_slice(), block.result.as_ref()) {
        // Shape A: `[Expression(Assign(...))], result: None`.
        ([only], None) => match &only.kind {
            HirStmtKind::Expression(expr) => expr,
            _ => return false,
        },
        // Shape B: `[], result: Some(Assign(...))`.
        ([], Some(expr)) => expr,
        _ => return false,
    };
    let HirExprKind::Assign(HirAssignExpr { target: lv, value }) = &assign_expr.kind else {
        return false;
    };
    let HirLValue::Local(id) = lv else {
        return false;
    };
    if *id != target {
        return false;
    }
    is_negation_of(value, target)
}

/// `true` iff `expr` is `0 - Local(target)` or `-Local(target)`.
/// Sema may emit either form depending on how the source spelled
/// the negation; both are accepted.
fn is_negation_of(expr: &HirExpr, target: LocalId) -> bool {
    match &expr.kind {
        HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Sub => {
            is_int_literal_zero(&ab.lhs) && is_local_with_id(&ab.rhs, target)
        }
        HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::Neg,
            operand,
        }) => is_local_with_id(operand, target),
        _ => false,
    }
}

/// `true` iff `expr` is `Local(target)`.
fn is_local_with_id(expr: &HirExpr, target: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == target)
}

/// `true` iff `expr` is `IntLiteral(0)`. Bool / float literals miss
/// — they don't share the integer-comparison shape.
fn is_int_literal_zero(expr: &HirExpr) -> bool {
    matches!(&expr.kind, HirExprKind::IntLiteral(0))
}

/// `true` iff `expr` is `IntLiteral(n)` with `n > 0`. Used as the
/// peephole's soundness gate (see `try_lower_pair`). Non-literal
/// divisors and zero / negative literals fall through to the
/// canonical lowering instead of the abs trick.
fn is_positive_int_literal(expr: &HirExpr) -> bool {
    matches!(&expr.kind, HirExprKind::IntLiteral(n) if *n > 0)
}

/// Whitelist of HIR types that the `@llvm.abs.iN` intrinsic accepts
/// directly. Smaller widths (i8 / i16) are valid LLVM-IR but Axle's
/// arithmetic is widened to i32 by sema, so they're listed for
/// completeness — never observed in practice.
fn is_supported_signed_int(ty: &HirType) -> bool {
    matches!(ty, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
}

/// Lower the matched pair: compute the modulo, call `@llvm.abs`,
/// bind/store the result. Mirrors the variable-decl / assign side
/// of `stmt::lower` for the half it replaces.
fn lower_abs_intro<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    intro: &AbsIntro<'_>,
) -> Result<(), CodegenError> {
    let abs_value = compute_abs_of_mod(cg, intro.ty, intro.dividend, intro.divisor)?;
    if intro.is_decl {
        bind_decl(cg, intro.local, intro.name, intro.ty, abs_value)
    } else {
        store_assign(cg, intro.local, intro.ty, abs_value)
    }
}

/// Emit `srem` then `@llvm.abs.iN(srem, false)`. Returns the abs
/// SSA value, already coerced to `result_ty`.
fn compute_abs_of_mod<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    result_ty: &HirType,
    dividend: &HirExpr,
    divisor: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lhs = cg.lower_expr(dividend)?;
    let rhs = cg.lower_expr(divisor)?;
    let lhs = super::super::numeric::coerce_numeric(cg, lhs, result_ty)?;
    let rhs = super::super::numeric::coerce_numeric(cg, rhs, result_ty)?;
    let rhs_int = rhs.into_int_value();
    let srem =
        cg.mcg
            .builder
            .build_int_signed_rem(lhs.into_int_value(), rhs_int, labels::LL_SREM)?;
    let abs = call_llvm_abs(cg, result_ty, srem)?;
    // Attach `!range !{i32 0, i32 c}` to the abs call when the
    // divisor is a positive literal: `abs(x % c) ∈ [0, c)`.
    // Refines downstream comparisons / array-index bound proofs
    // (e.g. `hist[bin] = ...` after `bin = abs(x % 2500000)` has
    // a known-safe upper bound). Skipped when the divisor is
    // non-const or non-positive.
    if let Some(c) = rhs_int.get_sign_extended_constant() {
        if c > 0 {
            if let Some(call_inst) = abs.as_instruction() {
                let bit_width = abs.get_type().get_bit_width();
                super::super::optimization::range_md::attach_int_range(
                    cg.context, call_inst, bit_width, 0, c as u64,
                );
            }
        }
    }
    Ok(abs.into())
}

/// Declare (lazily) and call the `@llvm.abs.iN` intrinsic for the
/// integer width matching `result_ty`. The second argument is the
/// `is_int_min_poison` flag — fixed to `false` so the result is
/// well-defined for any input (matching the source's
/// `if (v < 0) v = -v` shape, which would be UB on `INT_MIN` too).
fn call_llvm_abs<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    result_ty: &HirType,
    srem: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let int_ty = srem.get_type();
    let intrinsic_name = match result_ty {
        HirType::I8 => INTR_ABS_I8,
        HirType::I16 => INTR_ABS_I16,
        HirType::I32 => INTR_ABS_I32,
        HirType::I64 => INTR_ABS_I64,
        _ => return Err(internal_err(msg::SREM_ABS_UNSUPPORTED_TY)),
    };
    let bool_ty = cg.context.bool_type();
    let fn_ty = int_ty.fn_type(&[int_ty.into(), bool_ty.into()], false);
    let func = cg.declare_runtime_fn(intrinsic_name, fn_ty);
    let is_int_min_poison = bool_ty.const_zero();
    let site = cg.mcg.builder.build_call(
        func,
        &[srem.into(), is_int_min_poison.into()],
        labels::LL_SREM,
    )?;
    let v = super::super::ctx::llvm_helpers::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::LLVM_ABS_NO_VALUE))?;
    Ok(v.into_int_value())
}

/// Variable-decl side of the lowering: respect sema's `slot_class`
/// (`Direct` → SSA bind, `Alloca` → entry alloca + store + cache
/// prime). Mirrors `stmt::lower_variable_decl` for the init-only
/// path; the abs-replaces-modulo case never has `init: None`, so
/// the no-init branch from the original lowering is intentionally
/// absent here.
fn bind_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: LocalId,
    name: &str,
    ty: &HirType,
    value: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let slot_class = cg
        .state
        .local_slot_classes
        .get(&local.0)
        .copied()
        .unwrap_or(axle_hir::SlotClass::Alloca);
    let value = super::super::numeric::coerce_numeric(cg, value, ty)?;
    if matches!(slot_class, axle_hir::SlotClass::Direct) {
        cg.state
            .locals
            .insert(local.0, super::super::slot::LocalSlot::Direct(value));
        return Ok(());
    }
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, name)?;
    cg.mcg.builder.build_store(alloca, value)?;
    cg.state
        .locals
        .insert(local.0, super::super::slot::LocalSlot::Alloca(alloca));
    cg.record_local_load(local.0, value);
    Ok(())
}

/// Assign side of the lowering: re-use the existing slot's
/// pointer, store the abs value, and refresh the per-block load
/// cache so a downstream read of the same local in the same block
/// hits without reloading the alloca.
fn store_assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: LocalId,
    ty: &HirType,
    value: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let slot = cg.resolve_local(local, ctx_hint::SREM_ABS_ASSIGN)?;
    let value = super::super::numeric::coerce_numeric(cg, value, ty)?;
    match slot {
        super::super::slot::LocalSlot::Alloca(ptr) => {
            cg.mcg.builder.build_store(ptr, value)?;
            cg.record_local_load(local.0, value);
            Ok(())
        }
        super::super::slot::LocalSlot::Direct(_) => Err(internal_err(msg::SREM_ABS_DIRECT_LOCAL)),
    }
}
