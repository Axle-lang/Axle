//! Comparison op lowering: numeric `cmp` + dedicated pointer-pair
//! `cmp_pointers` path.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_float, expect_int, expect_ptr};
use axle_common::abi::{mod_path, stdlib_symbol, stdlib_text};
use axle_hir::{CmpOp, HirExpr, HirType, ScalarSignedness};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::BasicValueEnum;
use inkwell::{AddressSpace, FloatPredicate, IntPredicate};

/// Lower a comparison. Always yields an `i1` (bool).
///
/// `unified_ty` is the sema-stamped common operand type — codegen
/// reads it directly instead of re-running the promotion rule.
/// `signedness` is the sema stamp picking the `S*` vs `U*` integer
/// order predicate (every current scalar is signed).
pub(in crate::hir_codegen) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    unified_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l_raw = cg.lower_expr(lhs)?;
    let r_raw = cg.lower_expr(rhs)?;
    // A tagged `Nullable<value-primitive>` operand (a `{ i1, T }` struct)
    // on either side: `x == null` is a present-flag test, and
    // `x == concrete` folds the present flag into the payload compare —
    // `null` is unequal to every concrete value. Must precede every path
    // below, which all assume scalar / pointer operands and would
    // mis-handle the struct.
    if let Some(res) = cmp_nullable(cg, op, lhs, rhs, l_raw, r_raw, signedness)? {
        return Ok(res);
    }
    // `string | null` against a concrete `string`: content compare with a
    // null guard. Must precede the pointer shortcut, which would compare
    // the two `AxleString` pointers by identity.
    if let Some(res) = cmp_string_nullable(cg, op, lhs, rhs, l_raw, r_raw)? {
        return Ok(res);
    }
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
    let (l_raw, r_raw) = if crate::hir_codegen::aggregates::is_user_enum(cg, unified_ty) {
        (
            crate::hir_codegen::aggregates::unwrap_enum_tag(cg, l_raw)?,
            crate::hir_codegen::aggregates::unwrap_enum_tag(cg, r_raw)?,
        )
    } else {
        (l_raw, r_raw)
    };
    scalar_cmp(cg, op, l_raw, r_raw, unified_ty, signedness)
}

/// Numeric / char comparison once both operands are known scalars.
/// Coerces each side to `common_ty` (the sema-stamped promotion result)
/// and emits the float or integer predicate. Factored out so the
/// `Nullable<value-primitive>` payload compare reuses the exact same
/// rule on the unwrapped value. `signedness` (the sema stamp) picks the
/// `S*` vs `U*` order predicate on the integer path.
fn scalar_cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
    common_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = coerce_numeric(cg, l_raw, common_ty)?;
    let r = coerce_numeric(cg, r_raw, common_ty)?;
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
        let cmp_result = cg.ir().float_compare(
            pred,
            expect_float(l, "cmp lhs coerces to float")?,
            expect_float(r, "cmp rhs coerces to float")?,
            labels::LL_FCMP,
        )?;
        // Float compares accept fast-math flags too; stamp via the
        // underlying instruction.
        if let Some(inst) = cmp_result.as_instruction() {
            fast_math::apply_to_instruction(inst, cg.state.bindings.current_fp_mode);
        }
        Ok(cmp_result.into())
    } else {
        // Equality is signedness-invariant; the ordering predicates split
        // signed (`S*`) vs unsigned (`U*`) per the sema stamp. Every
        // current scalar is signed, so the `S*` arm is taken today.
        let pred = match (op, signedness.is_signed()) {
            (CmpOp::Eq, _) => IntPredicate::EQ,
            (CmpOp::NotEq, _) => IntPredicate::NE,
            (CmpOp::Less, true) => IntPredicate::SLT,
            (CmpOp::Less, false) => IntPredicate::ULT,
            (CmpOp::LessEq, true) => IntPredicate::SLE,
            (CmpOp::LessEq, false) => IntPredicate::ULE,
            (CmpOp::Greater, true) => IntPredicate::SGT,
            (CmpOp::Greater, false) => IntPredicate::UGT,
            (CmpOp::GreaterEq, true) => IntPredicate::SGE,
            (CmpOp::GreaterEq, false) => IntPredicate::UGE,
        };
        Ok(cg
            .ir()
            .int_compare(
                pred,
                expect_int(l, "cmp lhs coerces to int")?,
                expect_int(r, "cmp rhs coerces to int")?,
                labels::LL_ICMP,
            )?
            .into())
    }
}

/// `==` / `!=` where one operand is a tagged `Nullable<value-primitive>`
/// (`{ i1 present, T value }`). Returns `Some(i1)` when handled, `None`
/// when neither operand is a tagged nullable (the caller proceeds with
/// its scalar / pointer paths).
///
/// `null` participates in every comparison as a value that satisfies no
/// ordering and equals only itself: a present nullable compares by its
/// payload, an absent one is unequal to any concrete value (and to a
/// present nullable), `!= null` is "present", and two absent nullables
/// are equal. The result folds the present flag(s) into the payload
/// compare with `select`s — no branches, so the hot path stays cheap.
///
/// Three shapes for the other operand: the bare `null` literal (a null
/// pointer), a concrete scalar, or a second tagged nullable.
fn cmp_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
    use crate::hir_codegen::nullable;
    // Identify the tagged-nullable side, its payload type, and the other
    // operand.
    let (nv, inner, other_raw) = match (&lhs.ty, &rhs.ty) {
        (HirType::Nullable(inner), _) if inner.is_tagged_nullable_inner() => {
            (l_raw, inner.as_ref(), r_raw)
        }
        (_, HirType::Nullable(inner)) if inner.is_tagged_nullable_inner() => {
            (r_raw, inner.as_ref(), l_raw)
        }
        _ => return Ok(None),
    };
    // The tagged-nullable operand normally lowers to the `{ i1, T }`
    // struct. If it lowered to a pointer instead, it is a bare `null`
    // literal that happened to carry a tagged type annotation — defer to
    // the pointer-pair path (`ptr == null`) rather than treating it as a
    // struct.
    let Some(present) = nullable::present_flag(cg, nv)? else {
        return Ok(None);
    };
    let bool_ty = cg.context.bool_type();
    // The constant an absent operand contributes: `!= null` / a one-sided
    // mismatch is `true` only for `NotEq`; `==`-of-equals and every
    // ordering yield `false` when absent.
    let absent = bool_ty.const_int(u64::from(matches!(op, CmpOp::NotEq)), false);

    // Bare `null` literal on the other side (a null pointer): no payload to
    // compare — the result is the present flag (`!= null`) or its negation
    // (`== null`); an ordering against `null` is vacuously `false`.
    if matches!(other_raw, BasicValueEnum::PointerValue(_)) {
        let res = match op {
            CmpOp::NotEq => present.into(),
            CmpOp::Eq => cg.ir().not(present, labels::LL_NULLABLE_IS_NULL)?.into(),
            _ => absent.into(),
        };
        return Ok(Some(res));
    }

    // A second tagged nullable: both payloads exist only when both are
    // present. Both-absent compares equal (`== → true`); exactly one
    // present is a mismatch (`!= → true`); otherwise compare payloads.
    if matches!(other_raw, BasicValueEnum::StructValue(_)) {
        let other_present = nullable::present_flag(cg, other_raw)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let lv = nullable::extract_value(cg, nv)?;
        let rv = nullable::extract_value(cg, other_raw)?;
        let payload_cmp = expect_int(
            scalar_cmp(cg, op, lv, rv, inner, signedness)?,
            "nullable payload compare yields i1",
        )?;
        let both_present = cg
            .ir()
            .and(present, other_present, labels::LL_NULLABLE_IS_NULL)?;
        let neither = cg.ir().not(
            cg.ir()
                .or(present, other_present, labels::LL_NULLABLE_IS_NULL)?,
            labels::LL_NULLABLE_IS_NULL,
        )?;
        // both absent → `op == Eq`; exactly one present → `op == NotEq`.
        let both_absent = bool_ty.const_int(u64::from(matches!(op, CmpOp::Eq)), false);
        let one_sided = expect_int(
            cg.ir()
                .select(neither, both_absent, absent, labels::LL_NULLABLE_IS_NULL)?,
            "nullable one-sided select is i1",
        )?;
        let res = cg.ir().select(
            both_present,
            payload_cmp,
            one_sided,
            labels::LL_NULLABLE_IS_NULL,
        )?;
        return Ok(Some(res));
    }

    // Concrete value: compare the payload at the inner type, fold in the
    // present flag. An absent nullable yields the `absent` constant.
    let value = nullable::extract_value(cg, nv)?;
    let value_cmp = expect_int(
        scalar_cmp(cg, op, value, other_raw, inner, signedness)?,
        "nullable payload cmp yields i1",
    )?;
    let res =
        cg.mcg
            .builder
            .build_select(present, value_cmp, absent, labels::LL_NULLABLE_IS_NULL)?;
    Ok(Some(res))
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
    let fb = cg.ir();
    // Fast path: when both operands are pointers, LLVM accepts `icmp eq ptr`
    // directly — no need to detour through ptrtoint + int icmp. Saves two
    // instructions per pointer comparison.
    if let (BasicValueEnum::PointerValue(lp), BasicValueEnum::PointerValue(rp)) = (l_raw, r_raw) {
        return Ok(fb.ptr_compare(pred, lp, rp, labels::LL_ICMP)?.into());
    }
    let i64_ty = cg.context.i64_type();
    let li = match l_raw {
        BasicValueEnum::PointerValue(p) => fb.ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => expect_int(other, "cmp_pointers lhs must be int-like")?,
    };
    let ri = match r_raw {
        BasicValueEnum::PointerValue(p) => fb.ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => expect_int(other, "cmp_pointers rhs must be int-like")?,
    };
    Ok(fb.int_compare(pred, li, ri, labels::LL_ICMP)?.into())
}

/// Content equality for `string == string` / `string != string`.
/// Calls the pure-Axle `__stringEquals(a, b) : bool` and negates the
/// `i1` result for `!=`.
///
/// Load-bearing invariant: both operands are **non-null** `AxleString`
/// pointers. `__stringEquals` dereferences each operand immediately
/// (`strByteLen(a)` in `text.axle`), so a null operand would crash the
/// runtime. Safety here rests entirely on sema's assignability
/// discipline: `cmp` routes to this path only when `unified_ty` is bare
/// `String`, and sema stamps `unified_ty = String` only for non-nullable
/// `string` operands (a `Nullable<String>` is not assignable to `String`
/// without an explicit unwrap, and a bare `String` is never null by
/// construction). Any future assignability rule that relaxed this — e.g.
/// a monomorphised `HashMap<string, V>` key compare that let a nullable
/// key through — would have to add a null guard before reaching here.
fn cmp_strings<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let eq = string_equals(cg, l_raw, r_raw)?;
    match op {
        CmpOp::Eq => Ok(eq.into()),
        CmpOp::NotEq => Ok(cg.ir().not(eq, labels::LL_LNOT)?.into()),
        // Ordering on strings is rejected by sema (`is_ordered`).
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            Err(internal_err(msg::CMP_STRINGS_ORDERED_UNSUPPORTED))
        }
    }
}

/// Raw content equality `i1` for two **non-null** `AxleString` pointers,
/// via the pure-Axle `__stringEquals(a, b) : bool`. The null-discipline
/// invariant from [`cmp_strings`] applies: `__stringEquals` dereferences
/// each operand (`strByteLen`), so a null operand crashes. The only site
/// that may hold a nullable `string` — [`cmp_string_nullable`] — guards
/// the call behind a present check before reaching here.
fn string_equals<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(mod_path::TEXT, stdlib_text::STRING_EQUALS);
    let bool_ty = cg.context.bool_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let fn_ty = bool_ty.fn_type(
        &[
            BasicMetadataTypeEnum::PointerType(ptr_ty),
            BasicMetadataTypeEnum::PointerType(ptr_ty),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(&symbol, fn_ty)?;
    let site = cg.ir().call(func, &[a.into(), b.into()], labels::LL_NOOP)?;
    Ok(expect_int(
        cg.call_basic_value(site, msg::STRING_EQ_NATIVE_NO_VALUE.to_string())?,
        "__stringEquals returns bool",
    )?)
}

/// `string | null == string` / `!=` — content comparison where the
/// nullable side may be a null pointer. Returns `Some(i1)` when exactly
/// one operand is `Nullable<String>` and the other is a non-null
/// `String`; `None` otherwise (comparison against the bare `null`
/// literal is left to `cmp_pointers`, which a null-vs-pointer identity
/// check handles correctly). An absent (null) operand is never equal to
/// a concrete string, so the `__stringEquals` call is guarded behind a
/// present check and the null path merges in "not equal".
fn cmp_string_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
    let is_nullable_string =
        |t: &HirType| matches!(t, HirType::Nullable(inner) if matches!(**inner, HirType::String));
    let (nptr, other) = if is_nullable_string(&lhs.ty) && matches!(rhs.ty, HirType::String) {
        (l_raw, r_raw)
    } else if is_nullable_string(&rhs.ty) && matches!(lhs.ty, HirType::String) {
        (r_raw, l_raw)
    } else {
        return Ok(None);
    };
    // Strings are unordered (sema's `is_ordered` rejects `<` on them), so
    // only equality reaches here.
    if !matches!(op, CmpOp::Eq | CmpOp::NotEq) {
        return Ok(None);
    }
    let nptr = expect_ptr(nptr, "nullable string operand is a pointer")?;
    let function = cg
        .ir()
        .insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let present = cg
        .mcg
        .builder
        .build_is_not_null(nptr, labels::LL_NULLABLE_IS_NULL)?;
    let entry = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let cmp_bb = cg.ir().append_in(function, labels::LL_NULLABLE_STREQ);
    let merge_bb = cg.ir().append_in(function, labels::LL_NULLABLE_STREQ_MERGE);
    cg.ir().cond_br(present, cmp_bb, merge_bb)?;
    // Present path: the receiver is non-null, so the content compare is
    // safe. Absent path skips straight to the merge as "not equal".
    cg.ir().position(cmp_bb);
    let eq = string_equals(cg, nptr.into(), other)?;
    let cmp_exit = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    cg.ir().br(merge_bb)?;
    cg.ir().position(merge_bb);
    let bool_ty = cg.context.bool_type();
    let mut phi = cg.ir().phi_seal(bool_ty, labels::LL_NULLABLE_STREQ)?;
    phi.add_incoming(&bool_ty.const_zero(), entry)
        .add_incoming(&eq, cmp_exit);
    let equal = expect_int(phi.seal()?, "nullable string-eq phi joins two i1 values")?;
    let res = match op {
        CmpOp::Eq => equal,
        _ => cg.ir().not(equal, labels::LL_LNOT)?,
    };
    Ok(Some(res.into()))
}
