//! `match value { arm... }` chained-compare lowering. Handles every
//! supported `HirPattern` variant: `Wildcard`, `Binding`, the literal
//! family (`IntLiteral`, `BoolLiteral`, `CharLiteral`, `StringLiteral`,
//! `NullLiteral`), `IntRange`, `Or`, and `Struct`.
//! `HirPattern::Unsupported` fails loudly via
//! `CodegenError::Unsupported` so uncovered patterns never silently
//! compile as "never match".
//!
//! Every literal but the string one is an `icmp eq`. A string arm is
//! content equality through `__stringEquals`, and whether it needs a
//! null guard is read off the pattern — sema stamped it, because the
//! scrutinee arrives here as an untyped value.

use super::match_enum::match_enum_variant;
use super::ProgramCodegen;
use super::{mem, slot};
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::ops::cmp::strings::{string_equals_maybe_null, StringNullability};
use crate::hir_codegen::runtime::call_builder;
use crate::labels;
use axle_codegen_kernel::{expect_int, Addr};
use axle_hir::{HirExpr, HirPattern, HirType};
use inkwell::basic_block::BasicBlock;
use inkwell::types::IntType;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::IntPredicate;

/// The blocks and the slot every arm of one `match` site writes through.
///
/// They travel together from the site's opening to its last arm, so they are
/// one named group rather than four positionals of which two are blocks
/// (CONV-014).
struct MatchLayout<'ctx, 'a> {
    /// The function the arms append their blocks to.
    function: FunctionValue<'ctx>,
    /// Reached by every arm that completes, and where the result is read.
    merge_bb: BasicBlock<'ctx>,
    /// Entry-block slot holding the result. No initial `zero_of` store: a
    /// non-exhaustive fall-through is routed to `unreachable`, so the slot is
    /// only ever observed through an arm's store. A pre-store would silently
    /// materialise `""` / `0` / `false` for an unmatched scrutinee, making the
    /// match look like it had succeeded.
    merge_alloca: PointerValue<'ctx>,
    /// The type every arm's value is coerced to before the store.
    result_ty: &'a HirType,
}

pub(in crate::hir_codegen) fn match_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: &HirExpr,
    arms: &[axle_hir::HirMatchArm],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let scrutinee_val = cg.lower_expr(scrutinee)?;
    let llvm_result_ty = cg.mcg.type_mapper.map(result_ty)?;
    let function = cg.current_function()?;

    let layout = MatchLayout {
        function,
        merge_bb: cg.ir().append_in(function, labels::LL_MATCH_MERGE),
        merge_alloca: cg.build_entry_alloca(llvm_result_ty, labels::LL_MATCH_SLOT)?,
        result_ty,
    };

    for (index, arm) in arms.iter().enumerate() {
        lower_arm(cg, arm, index, scrutinee_val, &layout)?;
    }
    emit_nonexhaustive_abort(cg)?;

    cg.ir().position(layout.merge_bb);
    cg.ir()
        .load(llvm_result_ty, layout.merge_alloca, labels::LL_MATCH_VAL)
        .map_err(Into::into)
}

/// One arm: test the pattern, run its guard if it has one, lower its body into
/// the merge slot, and leave the builder on the block the next arm tests in.
fn lower_arm<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arm: &axle_hir::HirMatchArm,
    index: usize,
    scrutinee_val: BasicValueEnum<'ctx>,
    layout: &MatchLayout<'ctx, '_>,
) -> Result<(), CodegenError> {
    let arm_body_bb = cg
        .ir()
        .append_in(layout.function, &labels::ll_match_arm(index));
    let next_bb = cg
        .ir()
        .append_in(layout.function, &labels::ll_match_next(index));

    // Pattern-matching emission also discovers the arm's bindings — a
    // top-level `Binding` plus any nested inside a struct pattern. Each entry
    // records the `LocalId` and whatever slot was bound to it before, so the
    // arm's exit can put those back and keep every binding scoped to this arm.
    let mut bindings: Vec<(u32, Option<slot::LocalSlot<'ctx>>)> = Vec::new();
    let matches = pattern_matches(cg, &arm.pattern, scrutinee_val, &mut bindings)?;

    // A guarded arm evaluates its guard *after* the bindings are in scope and
    // before the body runs, so the matched case routes through a block of its
    // own. The bindings are already in `cg.state.bindings.locals`, which is how
    // the guard expression resolves them.
    let guard_bb = arm.guard.as_ref().map(|_| {
        cg.ir()
            .append_in(layout.function, &labels::ll_match_guard(index))
    });
    let on_match_bb = guard_bb.unwrap_or(arm_body_bb);
    cg.ir().cond_br(matches, on_match_bb, next_bb)?;

    if let Some(guard) = &arm.guard {
        cg.ir().position(on_match_bb);
        let guard_val = cg.lower_int(guard)?;
        cg.ir().cond_br(guard_val, arm_body_bb, next_bb)?;
    }

    cg.ir().position(arm_body_bb);
    let body_val = cg.lower_expr(&arm.body)?;
    store_arm_result(cg, body_val, layout)?;
    restore_bindings(cg, bindings);

    cg.ir().position(next_bb);
    Ok(())
}

/// Coerce the arm's value to the match's result type and store it, unless the
/// body already terminated its block.
///
/// The body may terminate itself through an inner `return` / `throw` /
/// `break` reached from a `Block` expression; storing and branching there
/// would emit a second terminator, which the verifier rejects. The coercion
/// sits inside that guard so no cast lands in a terminated block either.
///
/// Sema accepts arms narrower than the match's result type — a
/// `let x : i64 = match n { 0 => 1, _ => 2 }` whose literals are `i32` — and
/// unifies them to `result_ty`; the store needs the value at that exact width.
fn store_arm_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_val: BasicValueEnum<'ctx>,
    layout: &MatchLayout<'ctx, '_>,
) -> Result<(), CodegenError> {
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    let coerced = super::numeric::coerce_numeric(cg, body_val, layout.result_ty)?;
    cg.ir().store(layout.merge_alloca, coerced)?;
    cg.ir().br(layout.merge_bb)?;
    Ok(())
}

/// Put each binding's prior slot back, in reverse order so nested bindings
/// unwind in the order they were shadowed.
fn restore_bindings<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    bindings: Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) {
    for (id, prev) in bindings.into_iter().rev() {
        match prev {
            Some(slot) => {
                cg.state.bindings.locals.insert(id, slot);
            }
            None => {
                cg.state.bindings.locals.remove(&id);
            }
        }
    }
}

/// The tail reached when no arm matched.
///
/// Routed through `axle_panic_msg`, which prints the diagnostic and aborts.
/// Falling through to the merge instead would load whatever the uninitialised
/// slot held, and a bare `unreachable` lowers to `ud2` at `-O0` and `undef`
/// above it — neither tells the user what went wrong. Sema's exhaustiveness
/// check is queued; landing it would make this tail dead.
fn emit_nonexhaustive_abort<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    call_builder::emit_panic_msg(
        cg,
        msg::NONEXHAUSTIVE_MATCH_PANIC,
        labels::LL_MATCH_NONEXHAUSTIVE_ABORT,
    )
}

/// Lower a `HirPattern` into the `i1` comparison value that drives
/// `build_conditional_branch`. The dispatcher stays a one-arm-per-
/// variant match; each non-trivial branch delegates to a named
/// helper so a future variant lands by adding one arm + one helper,
/// not by growing this function.
///
/// Takes `&mut` because `IntRange` bounds are arbitrary HIR
/// expressions that need `lower_expr` to materialise. Const-foldable
/// bounds compile to the same IR as before — LLVM folds the int
/// compare against an integer constant.
///
/// `bindings` accumulates `(LocalId, prior_slot)` records as the
/// walker encounters `HirPattern::Binding` nodes. The caller drains
/// the vec after the arm body to restore prior slots — this keeps
/// every binding (top-level or nested inside a struct pattern)
/// scoped to a single arm.
fn pattern_matches<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    pat: &HirPattern,
    scrutinee: BasicValueEnum<'ctx>,
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<IntValue<'ctx>, CodegenError> {
    match pat {
        HirPattern::Wildcard => Ok(cg.const_bool(true)),
        HirPattern::Binding(local_id) => {
            // Materialise the scrutinee in the local's slot so the
            // arm body (and any guard) can read it. Sema mints a
            // fresh LocalId per pattern binder so collisions with a
            // previously bound name are vanishingly rare; the
            // `prev` capture preserves them anyway.
            let alloca =
                cg.entry_alloca_init(scrutinee.get_type(), scrutinee, labels::LL_MATCH_BIND)?;
            let prev = cg.state.bindings.locals.insert(
                local_id.0,
                slot::LocalSlot::Alloca(Addr::assume(alloca, scrutinee.get_type())),
            );
            bindings.push((local_id.0, prev));
            Ok(cg.const_bool(true))
        }
        HirPattern::IntLiteral(n) => match_int_eq(cg, scrutinee, *n as u64, true),
        HirPattern::BoolLiteral(b) => match_int_eq(cg, scrutinee, *b as u64, false),
        HirPattern::CharLiteral(c) => match_int_eq(cg, scrutinee, *c as u64, false),
        HirPattern::StringLiteral {
            value,
            scrutinee_nullable,
        } => match_string_literal(cg, scrutinee, *value, *scrutinee_nullable),
        HirPattern::NullLiteral => match_null_literal(cg, scrutinee),
        HirPattern::IntRange { lo, hi, inclusive } => {
            match_int_range(cg, scrutinee, lo, hi, *inclusive)
        }
        HirPattern::ConstEq {
            value,
            scrutinee_nullable,
        } => match_const_eq(cg, scrutinee, value, *scrutinee_nullable),
        HirPattern::Or(branches) => match_or(cg, branches, scrutinee, bindings),
        HirPattern::Struct { class_id, fields } => {
            match_struct(cg, scrutinee, *class_id, fields, bindings)
        }
        HirPattern::EnumVariant {
            enum_ty,
            variant_index,
            discriminant,
            bindings: binds,
        } => match_enum_variant(
            cg,
            scrutinee,
            *enum_ty,
            *variant_index,
            *discriminant,
            binds,
            bindings,
        ),
        HirPattern::Unsupported(what) => Err(unsupported(
            crate::error::msg::match_arm_pattern_unsupported(what),
        )),
    }
}

/// Lower a struct destructuring pattern. The scrutinee is a class
/// pointer (sema rejected mismatched types) — for each listed
/// field, GEP into the struct, load, and recurse `pattern_matches`
/// against the sub-pattern. AND the booleans together. An empty
/// field list (`Foo {}`) trivially matches.
fn match_struct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    class_id: axle_hir::TypeId,
    fields: &[(u32, HirPattern)],
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<IntValue<'ctx>, CodegenError> {
    if fields.is_empty() {
        return Ok(cg.const_bool(true));
    }
    let recv_ptr = match scrutinee {
        BasicValueEnum::PointerValue(p) => p,
        _ => {
            return Err(internal_err(msg::STRUCT_PATTERN_SCRUTINEE_NOT_PTR));
        }
    };
    let struct_ty = cg.resolve_struct_type(class_id)?;

    let mut acc: Option<IntValue<'ctx>> = None;
    for (field_idx, sub_pat) in fields {
        // Shift past the class `__type_id` header (no-op for structs).
        let phys_idx = cg.phys_field_index(class_id, *field_idx);
        let gep = mem::cached_struct_field_gep(
            cg,
            struct_ty,
            recv_ptr,
            phys_idx,
            &labels::ll_field_gep(phys_idx),
        )?;
        // Load the field with its declared LLVM type. The struct
        // layout already encoded the right elem type, so a
        // `build_load` against the loaded BasicTypeEnum reads the
        // exact width.
        // The width is the address's — asked of the struct once, by the GEP
        // that computed the offset, rather than a second time here.
        let field_val = cg.ir().load_at(gep, labels::LL_FIELD_LOAD)?;
        let sub_match = pattern_matches(cg, sub_pat, field_val, bindings)?;
        acc = Some(match acc {
            None => sub_match,
            Some(prev) => cg.ir().and(prev, sub_match, labels::LL_MATCH_AND)?,
        });
    }
    // The `fields.is_empty()` fast-path above guarantees `acc` is `Some` by the
    // time the loop exits. The fallback for "no fields to compare" is
    // "always matches" — the same answer the fast-path returns — rather
    // than a panic, so a missing `acc` degrades safely.
    Ok(acc.unwrap_or_else(|| cg.const_bool(true)))
}

/// Lower an or-pattern: `(scrut matches a) | (scrut matches b) | …`.
/// Folds each branch's `i1` result with `build_or` so the dispatcher
/// gets a single bool back. An empty branch list is a sema bug
/// (it would always match nothing) — fail loudly with `Internal`
/// instead of silently emitting `const_bool(false)`, which would
/// compile to a match arm that never fires.
fn match_or<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    branches: &[HirPattern],
    scrutinee: BasicValueEnum<'ctx>,
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let mut iter = branches.iter();
    let Some(first) = iter.next() else {
        return Err(internal_err(msg::MATCH_OR_EMPTY_BRANCHES));
    };
    let mut acc = pattern_matches(cg, first, scrutinee, bindings)?;
    for branch in iter {
        let next = pattern_matches(cg, branch, scrutinee, bindings)?;
        acc = cg.ir().or(acc, next, labels::LL_MATCH_OR)?;
    }
    Ok(acc)
}

/// `null` pattern — matches when the scrutinee pointer is null.
/// Sema already required a pointer-shaped scrutinee on this path,
/// so a non-pointer value is a sema bug surfaced as `Internal`.
fn match_null_literal<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let p = match scrutinee {
        BasicValueEnum::PointerValue(p) => p,
        _ => {
            return Err(internal_err(msg::NULL_PATTERN_SCRUTINEE_NOT_PTR));
        }
    };
    cg.ir()
        .is_null(p, labels::LL_MATCH_IS_NULL)
        .map_err(Into::into)
}

/// Emit `icmp eq scrutinee, <const>` for a single literal arm
/// (int, bool, char). `signed` mirrors how the constant is encoded
/// against `IntType::const_int` so negative i32 / i64 patterns
/// compare correctly.
fn match_int_eq<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    value: u64,
    signed: bool,
) -> Result<IntValue<'ctx>, CodegenError> {
    let sv = expect_int(
        scrutinee,
        "match literal-arm scrutinee lowers to an integer",
    )?;
    let lit = cg.ir().const_int_of(sv.get_type(), value, signed);
    cg.ir()
        .int_compare(IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
        .map_err(Into::into)
}

/// Emit content equality for a string literal arm: materialise the
/// literal, then compare against the scrutinee through
/// `__stringEquals`.
///
/// The literal comes from the one path that emits string globals, so it
/// carries `STRING_STATIC_LEN_TAG` and `axle_string_free` no-ops on it —
/// a string arm owns nothing and adds no teardown to the match.
///
/// `scrutinee_nullable` is read, never derived: `__stringEquals`
/// dereferences both operands, and a `string | null` scrutinee reaching
/// it unguarded is a crash, not a wrong answer.
fn match_string_literal<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    value: axle_hir::StringId,
    scrutinee_nullable: bool,
) -> Result<IntValue<'ctx>, CodegenError> {
    let literal = super::leaves::string_literal::lower(cg, value.0)?;
    let nullability = StringNullability::from_stamp(scrutinee_nullable);
    string_equals_maybe_null(cg, scrutinee, literal, nullability)
}

/// Lower a range pattern (`lo..hi` / `lo..=hi`) to
/// `(scrut >= lo) & (scrut < hi)` (or `<= hi` when inclusive). Both
/// halves use signed comparisons so negative bounds work; the trailing
/// `build_and` produces the single `i1` the dispatcher returns.
///
/// Lo / hi are arbitrary HIR expressions (constant or runtime) —
/// `lower_expr` materialises them; LLVM folds the constant case at
/// -O1+. Both are coerced to the scrutinee's integer type so a
/// pattern bound declared as `i64` matches an `i32` scrutinee
/// without an LLVM type mismatch.
fn match_int_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    lo: &axle_hir::HirExpr,
    hi: &axle_hir::HirExpr,
    inclusive: bool,
) -> Result<IntValue<'ctx>, CodegenError> {
    let sv = expect_int(scrutinee, "match range scrutinee lowers to an integer")?;
    let int_ty = sv.get_type();
    let lo_val = coerce_to_int_type(cg, lo, int_ty)?;
    let hi_val = coerce_to_int_type(cg, hi, int_ty)?;
    let upper_pred = if inclusive {
        IntPredicate::SLE
    } else {
        IntPredicate::SLT
    };
    let ge_lo = cg
        .ir()
        .int_compare(IntPredicate::SGE, sv, lo_val, labels::LL_MATCH_EQ)?;
    let lt_hi = cg
        .ir()
        .int_compare(upper_pred, sv, hi_val, labels::LL_MATCH_EQ)?;
    cg.ir()
        .and(ge_lo, lt_hi, labels::LL_MATCH_AND)
        .map_err(Into::into)
}

/// Lower a `CONST` pattern: `scrutinee == value`, where `value` is the
/// resolved constant reference sema produced (a `Local` / `Param` /
/// `Global` read). Evaluated at the match site, so a constant that is
/// not compile-time foldable still compares.
///
/// Sema admits a const pattern for an integer, `bool`, `char` or
/// `string`. The first three are one `icmp eq` — reusing the same
/// width-coercing path as a range bound. A `string` const is content
/// equality, the same `__stringEquals` a string *literal* arm emits:
/// comparing two `AxleString` pointers with `icmp eq` would answer
/// identity, so two equal strings at different addresses would miss
/// their arm and fall through in silence.
///
/// The const is read through `HirExpr::ty` rather than probed for its
/// LLVM shape: `string` and every pointer-backed type lower to the same
/// opaque `ptr`, so the LLVM value cannot tell them apart.
///
/// `scrutinee_nullable` is read, never derived, and it is a fact about the
/// **scrutinee**, not about the const: the guard `string_equals_maybe_null`
/// installs protects its first operand, which is what `__stringEquals`
/// dereferences.
fn match_const_eq<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    value: &axle_hir::HirExpr,
    scrutinee_nullable: bool,
) -> Result<IntValue<'ctx>, CodegenError> {
    if matches!(value.ty, HirType::String) {
        let val = cg.lower_expr(value)?;
        let nullability = StringNullability::from_stamp(scrutinee_nullable);
        return string_equals_maybe_null(cg, scrutinee, val, nullability);
    }
    let sv = expect_int(
        scrutinee,
        "match const-pattern scrutinee lowers to an integer",
    )?;
    let val = coerce_to_int_type(cg, value, sv.get_type())?;
    cg.ir()
        .int_compare(IntPredicate::EQ, sv, val, labels::LL_MATCH_EQ)
        .map_err(Into::into)
}

/// Lower `expr` and zext / sext / truncate it to `target_ty` so the
/// `int_compare` operands share a width. The pattern bound is sema-
/// checked numeric so `into_int_value` is safe; truncation discards
/// the upper bits without diagnosis (sema would have rejected an
/// out-of-range literal earlier).
fn coerce_to_int_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &axle_hir::HirExpr,
    target_ty: IntType<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let v = cg.lower_int(expr)?;
    if v.get_type() == target_ty {
        return Ok(v);
    }
    cg.ir()
        .int_cast_sign_flag(v, target_ty, true, labels::LL_MATCH_COERCE)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::expr::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirMatch, HirMatchArm, HirNodeId, HirPattern,
        HirProgram, HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// An arm body that terminates the block (an inner `return`) must
    /// not get a trailing store + branch appended — that would put a
    /// second terminator in the block and fail LLVM verification.
    #[test]
    fn match_arm_with_returning_body_verifies() {
        // arm 0 body: `{ return 1; }` — a block expr that terminates.
        let returning_body = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(int(1))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ))),
        );
        let m = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(int(0)),
                arms: vec![
                    HirMatchArm {
                        pattern: HirPattern::IntLiteral(0),
                        guard: None,
                        body: returning_body,
                        span: Span::dummy(),
                    },
                    HirMatchArm {
                        pattern: HirPattern::Wildcard,
                        guard: None,
                        body: int(2),
                        span: Span::dummy(),
                    },
                ],
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(m)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }
}
