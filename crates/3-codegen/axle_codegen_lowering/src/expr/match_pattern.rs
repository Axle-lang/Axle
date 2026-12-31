//! Compiling a [`HirPattern`] to the `i1` that decides whether an arm is taken.
//!
//! One function per pattern family behind a dispatcher with one arm per
//! variant, so a new [`HirPattern`] variant adds one arm and one helper.
//!
//! Emits no control flow, since the caller owns the blocks: the product is a
//! value plus the bindings the pattern brought into scope, which the arm's exit
//! unwinds.

use axle_hir_core::ids::{LocalId, StringId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::pattern::HirPattern;

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Int, Value};
use axle_codegen_llvm_kernel::regions::{GuardChain, GuardChainLabels};
use axle_codegen_llvm_kernel::types::IntRepr;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::leaves::string_literal;
use super::match_enum::{match_enum_variant, EnumVariantArm};
use super::range_value::UpperBound;
use super::{mem, slot, ProgramCodegen};
use crate::aggregates::VariantSelector;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use crate::ops::cmp::strings::{string_equals_maybe_null, StringNullability};
use crate::read;
use crate::types::nullable;

/// What a pattern is tested against: the value, and the integer reading the
/// scrutinee's own type gives its bits.
///
/// An ordered range test needs the reading, because a `u8` holding 200 is below
/// 100 as an `i8` and the bits alone cannot say which.
#[derive(Clone, Copy)]
pub(super) struct PatternSubject<'ctx> {
    /// The scrutinee, or the field a sub-pattern tests.
    pub value: Value<'ctx>,
    /// How its integer bits are ordered.
    pub signedness: Signedness,
}

impl<'ctx> PatternSubject<'ctx> {
    /// The subject of a value of source type `ty`.
    pub(super) fn of_type(value: Value<'ctx>, ty: &HirType) -> Self {
        Self {
            value,
            signedness: Signedness::from_signed(ty.scalar_signedness().is_signed()),
        }
    }
}

/// A string-comparing pattern's target, with the scrutinee fact that decides
/// whether the comparison needs a null guard.
struct StringProbe<T> {
    target: T,
    nullability: StringNullability,
}

/// A range pattern's bounds.
struct RangeBounds<'a> {
    lo: &'a HirExpr,
    hi: &'a HirExpr,
    upper: UpperBound,
}

/// A struct pattern: the class, and the `(field index, sub-pattern)` pairs it
/// lists.
struct StructPattern<'a> {
    class_id: TypeId,
    fields: &'a [(FieldIndex, HirPattern)],
}

/// An integer-literal arm: the value and what fills the width above its bits.
struct IntLiteral {
    value: u64,
    fill: SignFill,
}

/// Lowers a `HirPattern` into the `i1` that drives the arm's conditional branch.
///
/// `IntRange` bounds are arbitrary HIR expressions that `lower_expr` has to
/// materialise; LLVM folds the constant case.
///
/// `bindings` accumulates `(LocalId, prior_slot)` records for each
/// [`HirPattern::Binding`]; the caller restores the prior slots after the arm
/// body, which scopes every binding to a single arm.
pub(super) fn pattern_matches<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    pat: &HirPattern,
    subject: PatternSubject<'ctx>,
    bindings: &mut Vec<(LocalId, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<Cond<'ctx>, CodegenError> {
    let scrutinee = subject.value;
    match pat {
        HirPattern::Wildcard => Ok(cg.const_bool(true)),
        HirPattern::Binding(local_id) => {
            bind_binder_local(cg, *local_id, scrutinee, bindings)?;
            Ok(cg.const_bool(true))
        }
        // Only an integer literal may be negative, so only its high bit fills
        // the scrutinee's width; a `bool` is one bit and a `char` a Unicode scalar.
        HirPattern::IntLiteral(n) => {
            let literal = IntLiteral {
                value: *n as u64,
                fill: SignFill::SignExtended,
            };
            match_int_eq(cg, scrutinee, literal)
        }
        HirPattern::BoolLiteral(b) => {
            let literal = IntLiteral {
                value: u64::from(*b),
                fill: SignFill::Zeroed,
            };
            match_int_eq(cg, scrutinee, literal)
        }
        HirPattern::CharLiteral(c) => {
            let literal = IntLiteral {
                value: u64::from(*c),
                fill: SignFill::Zeroed,
            };
            match_int_eq(cg, scrutinee, literal)
        }
        HirPattern::StringLiteral {
            value,
            scrutinee_nullable,
        } => {
            let probe = StringProbe {
                target: *value,
                nullability: StringNullability::from_stamp(*scrutinee_nullable),
            };
            match_string_literal(cg, scrutinee, probe)
        }
        HirPattern::NullLiteral => match_null_literal(cg, scrutinee),
        HirPattern::IntRange { lo, hi, inclusive } => {
            let upper = UpperBound::from_inclusive(*inclusive);
            match_int_range(cg, subject, RangeBounds { lo, hi, upper })
        }
        HirPattern::ConstEq {
            value,
            scrutinee_nullable,
        } => {
            let probe = StringProbe {
                target: &**value,
                nullability: StringNullability::from_stamp(*scrutinee_nullable),
            };
            match_const_eq(cg, subject, probe)
        }
        HirPattern::Or(branches) => match_or(cg, branches, subject, bindings),
        HirPattern::Struct { class_id, fields } => {
            let pattern = StructPattern {
                class_id: *class_id,
                fields,
            };
            match_struct(cg, scrutinee, pattern, bindings)
        }
        HirPattern::EnumVariant {
            enum_ty,
            variant_index,
            discriminant,
            bindings: payload,
        } => {
            let arm = EnumVariantArm {
                enum_ty: *enum_ty,
                variant: VariantSelector {
                    index: *variant_index,
                    discriminant: *discriminant,
                },
                payload,
                bindings,
            };
            match_enum_variant(cg, scrutinee, arm)
        }
        HirPattern::Unsupported(what) => Err(unsupported(msg::match_arm_pattern_unsupported(what))),
    }
}

/// Lowers a struct destructuring pattern: for each listed field of the class
/// pointer scrutinee (sema rejected mismatched types), GEP, load, recurse into
/// the sub-pattern, and AND the results. An empty field list (`Foo {}`) matches.
fn match_struct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    pattern: StructPattern<'_>,
    bindings: &mut Vec<(LocalId, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<Cond<'ctx>, CodegenError> {
    let StructPattern { class_id, fields } = pattern;
    if fields.is_empty() {
        return Ok(cg.const_bool(true));
    }
    let recv_ptr = scrutinee
        .as_pointer()
        .ok_or_else(|| internal_err(msg::STRUCT_PATTERN_SCRUTINEE_NOT_PTR))?;
    let struct_ty = cg.resolve_struct_type(class_id)?;

    let mut acc: Option<Cond<'ctx>> = None;
    for (field_idx, sub_pat) in fields {
        let phys_idx = cg.phys_field_index(class_id, *field_idx);
        let gep = mem::cached_struct_field_gep(
            cg,
            struct_ty,
            recv_ptr,
            phys_idx,
            &labels::ll_field_gep(phys_idx),
        )?;
        // The load width is the address's, from the GEP that computed the offset.
        let field_val = cg.ir().load_at(gep, labels::LL_FIELD_LOAD)?;
        let ty = read::class::field_type(cg, class_id, *field_idx)
            .ok_or_else(|| internal_err(msg::STRUCT_PATTERN_FIELD_TYPE_UNRESOLVED))?;
        let field_subject = PatternSubject::of_type(field_val, ty);
        let sub_match = pattern_matches(cg, sub_pat, field_subject, bindings)?;
        acc = Some(match acc {
            None => sub_match,
            Some(prev) => cg.ir().cond_and(prev, sub_match, labels::LL_MATCH_AND)?,
        });
    }
    // `acc` is `Some` after the loop, the empty case having returned above; the
    // fallback is the same "matches".
    Ok(acc.unwrap_or_else(|| cg.const_bool(true)))
}

/// Bind `local` to `value` for the arm: an entry-block alloca initialised with
/// the value, registered in the arm's binding table. `bindings` records the
/// slot the local had before, which the arm's exit restores.
///
/// A `LocalId` binds once per arm — sema mints a fresh id per binder and
/// refuses a binder inside an or-pattern — so the slot is always fresh.
pub(super) fn bind_binder_local<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    local: LocalId,
    value: Value<'ctx>,
    bindings: &mut Vec<(LocalId, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<(), CodegenError> {
    let alloca = cg.entry_alloca_init(value.repr(), value, labels::LL_MATCH_BIND)?;
    let prev = cg
        .state
        .bindings
        .locals
        .insert(local, slot::LocalSlot::Alloca(alloca));
    bindings.push((local, prev));
    Ok(())
}

/// Lowers an or-pattern: one test block per branch, so a branch's
/// dereferencing sub-pattern runs only while its own predicate holds.
///
/// The hit and miss paths join behind a φ carrying the folded answer, so the
/// caller still reads one predicate. An empty branch list is a sema bug.
fn match_or<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    branches: &[HirPattern],
    subject: PatternSubject<'ctx>,
    bindings: &mut Vec<(LocalId, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<Cond<'ctx>, CodegenError> {
    let [first, rest @ ..] = branches else {
        return Err(internal_err(msg::MATCH_OR_EMPTY_BRANCHES));
    };
    if rest.is_empty() {
        return pattern_matches(cg, first, subject, bindings);
    }
    let mut chain = GuardChain::open(
        &cg.ir(),
        GuardChainLabels {
            hit: labels::LL_MATCH_OR_HIT,
            miss: labels::LL_MATCH_OR_MISS,
            join: labels::LL_MATCH_OR_JOIN,
            test: labels::ll_match_or_test,
        },
    )?;
    for (index, branch) in branches.iter().enumerate() {
        let predicate = pattern_matches(cg, branch, subject, bindings)?;
        // The block this link falls to tests the branch after `index`.
        chain.test(&cg.ir(), predicate, index + 1)?;
    }
    Ok(chain.seal(
        &cg.ir(),
        cg.const_bool(true),
        cg.const_bool(false),
        labels::LL_MATCH_OR_PHI,
    )?)
}

/// `null` pattern: matches a tagged pair whose flag is down, or a null pointer. Sema
/// requires a nullable scrutinee here, so anything else is an internal error.
fn match_null_literal<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    if let Some(present) = nullable::present_flag(cg, scrutinee)? {
        return Ok(cg.ir().cond_not(present, labels::LL_MATCH_IS_NULL)?);
    }
    let p = scrutinee
        .as_pointer()
        .ok_or_else(|| internal_err(msg::NULL_PATTERN_SCRUTINEE_NOT_PTR))?;
    cg.ir()
        .is_null(p, labels::LL_MATCH_IS_NULL)
        .map_err(Into::into)
}

/// `icmp eq scrutinee, <const>` for an int, bool or char literal arm;
/// `literal.fill` says what the width above the literal's bits takes, so a
/// negative `i32` / `i64` pattern compares correctly.
fn match_int_eq<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    literal: IntLiteral,
) -> Result<Cond<'ctx>, CodegenError> {
    let sv = downcast::expect_int(
        scrutinee,
        "match literal-arm scrutinee lowers to an integer",
    )?;
    let lit = cg.ir().const_bits(sv.repr(), literal.value, literal.fill);
    cg.ir()
        .int_compare(IntCmp::Eq, sv, lit, labels::LL_MATCH_EQ)
        .map_err(Into::into)
}

/// Content equality for a string literal arm, through `__stringEquals`.
///
/// The literal comes from the one path that emits string globals, so it carries
/// `STRING_STATIC_LEN_TAG` and `axle_string_free` no-ops on it: a string arm
/// owns nothing and adds no teardown.
///
/// `scrutinee_nullable` is read, not derived: `__stringEquals` dereferences both
/// operands, and an unguarded `string | null` scrutinee is a crash, not a wrong
/// answer.
fn match_string_literal<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    probe: StringProbe<StringId>,
) -> Result<Cond<'ctx>, CodegenError> {
    let literal = string_literal::lower(cg, probe.target)?;
    string_equals_maybe_null(cg, scrutinee, literal, probe.nullability)
}

/// Lowers a range pattern (`lo..hi` / `lo..=hi`) to `(scrut >= lo) & (scrut <
/// hi)`, `<= hi` when inclusive. Both halves order the bits by the scrutinee's
/// own signedness, so a `u8` 200 lies inside `100..=255` while an `i8` -56 does
/// not.
///
/// Lo / hi are arbitrary HIR expressions, constant or runtime. Both are coerced
/// to the scrutinee's integer type so an `i64` bound matches an `i32` scrutinee
/// without a type mismatch.
fn match_int_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    subject: PatternSubject<'ctx>,
    bounds: RangeBounds<'_>,
) -> Result<Cond<'ctx>, CodegenError> {
    let sv = downcast::expect_int(subject.value, "match range scrutinee lowers to an integer")?;
    let int_ty = sv.repr();
    let lo_val = coerce_to_int_type(cg, bounds.lo, int_ty)?;
    let hi_val = coerce_to_int_type(cg, bounds.hi, int_ty)?;
    let upper_rel = match bounds.upper {
        UpperBound::Inclusive => OrderRel::Le,
        UpperBound::Exclusive => OrderRel::Lt,
    };
    let upper_pred = IntCmp::ordered(upper_rel, subject.signedness);
    let ge_lo = cg.ir().int_compare(
        IntCmp::ordered(OrderRel::Ge, subject.signedness),
        sv,
        lo_val,
        labels::LL_MATCH_EQ,
    )?;
    let lt_hi = cg
        .ir()
        .int_compare(upper_pred, sv, hi_val, labels::LL_MATCH_EQ)?;
    cg.ir()
        .cond_and(ge_lo, lt_hi, labels::LL_MATCH_AND)
        .map_err(Into::into)
}

/// Lowers a `CONST` pattern: `scrutinee == value`, `value` being the resolved
/// constant reference sema produced (a `Local` / `Param` / `Global` read),
/// evaluated at the match site so a constant that is not compile-time foldable
/// still compares.
///
/// Sema admits an integer, `bool`, `char` or `string` const. The first three
/// are one `icmp eq`, through the width-coercing path of a range bound.
///
/// A `string` const is content equality, the `__stringEquals` of a string
/// *literal* arm: `icmp eq` on two `AxleString` pointers would answer identity,
/// and equal strings at different addresses would miss their arm in silence.
///
/// The const is read through `HirExpr::ty`, since `string` and every
/// pointer-backed type lower to the same opaque `ptr`.
///
/// `scrutinee_nullable` is read, not derived, and is a fact about the
/// **scrutinee**: `string_equals_maybe_null` guards its first operand, the one
/// `__stringEquals` dereferences.
fn match_const_eq<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    subject: PatternSubject<'ctx>,
    probe: StringProbe<&HirExpr>,
) -> Result<Cond<'ctx>, CodegenError> {
    let value = probe.target;
    if matches!(value.ty, HirType::String) {
        let val = cg.lower_expr(value)?;
        return string_equals_maybe_null(cg, subject.value, val, probe.nullability);
    }
    let sv = downcast::expect_int(
        subject.value,
        "match const-pattern scrutinee lowers to an integer",
    )?;
    let val = coerce_to_int_type(cg, value, sv.repr())?;
    cg.ir()
        .int_compare(IntCmp::Eq, sv, val, labels::LL_MATCH_EQ)
        .map_err(Into::into)
}

/// Lowers `expr` and zext / sext / truncates it to `target_ty` so the
/// `int_compare` operands share a width. The extension follows the bound's own
/// type (an unsigned bound with its high bit set is not negative). Truncation
/// discards upper bits without diagnosis; sema rejects an out-of-range literal.
fn coerce_to_int_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    target_ty: IntRepr<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let v = cg.lower_int(expr)?;
    if v.repr() == target_ty {
        return Ok(v);
    }
    let extension = Signedness::from_signed(expr.ty.scalar_signedness().is_signed());
    cg.ir()
        .int_resize(v, target_ty, extension, labels::LL_MATCH_COERCE)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::calls::{self, FnParams};
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::types::{Packing, Repr};

    use super::*;
    use crate::CodegenOptions;

    /// A `ProgramCodegen` over an empty program, positioned in a `void` probe whose
    /// one parameter has the shape `param`. The subject is a parameter rather than a
    /// constant, so the compares a pattern emits are not folded away by the builder.
    fn probe_with_param<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
        param: impl Into<Repr<'ctx>>,
    ) -> (ProgramCodegen<'ctx, 'hir>, Value<'ctx>) {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "match_pattern_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let signature = FnParams::new().and(param).fn_type_void(context.types());
        let probe = cg.mcg.module.declare_function("probe", signature, None);
        let entry = cg.ir().append_in(probe, "entry");
        cg.ir().position(entry);
        let subject = calls::nth_param(probe, 0).expect("the probe declares its one parameter");
        (cg, subject)
    }

    /// Terminates the probe and prints the module, so a test reads what the pattern
    /// emitted and nothing that follows it.
    fn finish_probe(cg: &mut ProgramCodegen<'_, '_>) -> String {
        cg.ir().ret(None).expect("the probe must terminate");
        cg.mcg.module.ir_text()
    }

    /// The message of an internal refusal; any other outcome fails the test.
    fn internal_refusal(err: Option<CodegenError>) -> String {
        match err {
            Some(CodegenError::Internal { message }) => message,
            other => panic!("expected an internal refusal, got {other:?}"),
        }
    }

    fn int_literal(value: i128, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(value),
        )
    }

    /// A wildcard matches every subject and binds nothing: the arm is taken by
    /// construction, so its predicate is the constant `true`.
    #[test]
    fn test_pattern_matches_wildcard_is_constant_true_and_binds_nothing() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        let cond = pattern_matches(
            &mut cg,
            &HirPattern::Wildcard,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("a wildcard must lower");

        assert_eq!(
            cond.as_int().zero_extended(),
            Some(1),
            "a wildcard predicate must be the constant true"
        );
        assert!(bindings.is_empty(), "a wildcard introduces no local");
    }

    /// A binder takes the scrutinee into a fresh local for the arm, and records that
    /// it had no earlier slot so the arm's exit has nothing to restore but the
    /// removal.
    #[test]
    fn test_pattern_matches_binding_brings_the_local_into_scope_with_no_prior_slot() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        let cond = pattern_matches(
            &mut cg,
            &HirPattern::Binding(LocalId::new(7)),
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("a binder must lower");

        assert_eq!(bindings.len(), 1, "one binder records one restore entry");
        assert_eq!(
            bindings[0].0,
            LocalId::new(7),
            "the entry names the binder's local"
        );
        assert!(
            bindings[0].1.is_none(),
            "a fresh binder had no earlier slot to restore"
        );
        assert!(
            cg.state.bindings.locals.get(&LocalId::new(7)).is_some(),
            "the bound local must be in scope for the arm"
        );
        assert_eq!(
            cond.as_int().zero_extended(),
            Some(1),
            "a binder always matches"
        );
    }

    /// An integer literal is an equality test against the subject's own width.
    #[test]
    fn test_pattern_matches_int_literal_compares_the_subject_for_equality() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &HirPattern::IntLiteral(5),
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("an integer literal pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("icmp eq i32"),
            "an integer literal arm must be an equality compare at the subject's width"
        );
        assert!(bindings.is_empty(), "a literal pattern binds nothing");
    }

    /// The range's ordering follows the subject's signedness: a signed subject is
    /// compared with signed predicates, so a negative value is below a non-negative
    /// lower bound.
    #[test]
    fn test_pattern_matches_signed_int_range_orders_the_subject_signed() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let pattern = HirPattern::IntRange {
            lo: Box::new(int_literal(0, HirType::I32)),
            hi: Box::new(int_literal(10, HirType::I32)),
            inclusive: false,
        };
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("a signed range pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("icmp sge i32"),
            "the lower bound of a signed subject is a signed compare"
        );
        assert!(
            ir.contains("icmp slt i32"),
            "an exclusive upper bound is a strict signed compare"
        );
    }

    /// The same bits order differently under the other signedness: a `u32` subject
    /// with its high bit set lies above the bound, so the compares must be unsigned.
    #[test]
    fn test_pattern_matches_unsigned_int_range_orders_the_subject_unsigned() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let pattern = HirPattern::IntRange {
            lo: Box::new(int_literal(100, HirType::U32)),
            hi: Box::new(int_literal(255, HirType::U32)),
            inclusive: true,
        };
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::U32),
            &mut bindings,
        )
        .expect("an unsigned range pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("icmp uge i32"),
            "the lower bound of an unsigned subject is an unsigned compare"
        );
        assert!(
            ir.contains("icmp ule i32"),
            "an inclusive upper bound is a non-strict unsigned compare"
        );
        assert!(
            !ir.contains("icmp sge i32"),
            "an unsigned subject must not be ordered by signed predicates"
        );
    }

    /// Two branches each test the subject, and their results join on a phi so the
    /// caller still reads one predicate.
    #[test]
    fn test_pattern_matches_or_of_two_branches_joins_the_branches_on_a_phi() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let pattern = HirPattern::Or(vec![HirPattern::IntLiteral(1), HirPattern::IntLiteral(2)]);
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("an or-pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("phi i1"),
            "an or-pattern with two branches must join its hit and miss paths on a phi"
        );
    }

    /// A single-branch or-pattern is the branch itself, with no join to build.
    #[test]
    fn test_pattern_matches_or_of_one_branch_is_that_branch_with_no_join() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let pattern = HirPattern::Or(vec![HirPattern::IntLiteral(1)]);
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("a single-branch or-pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("icmp eq i32"),
            "the lone branch must still compare the subject"
        );
        assert!(
            !ir.contains("phi i1"),
            "a single branch needs no join, so no phi may be built"
        );
    }

    /// An or-pattern with no branches is a sema bug, reported as an internal error.
    #[test]
    fn test_pattern_matches_or_without_branches_is_refused_as_an_internal_error() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        let err = pattern_matches(
            &mut cg,
            &HirPattern::Or(Vec::new()),
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .err();

        assert_eq!(
            internal_refusal(err),
            msg::MATCH_OR_EMPTY_BRANCHES,
            "an empty or-pattern must name the sema invariant it broke"
        );
    }

    /// A pattern the lowering does not know is a user-facing unsupported feature,
    /// not an internal error.
    #[test]
    fn test_pattern_matches_unsupported_pattern_is_an_unsupported_feature() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        let err = pattern_matches(
            &mut cg,
            &HirPattern::Unsupported("float range".to_string()),
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect_err("an unsupported pattern must be refused");

        assert!(
            matches!(err, CodegenError::Unsupported { .. }),
            "an unsupported pattern must surface as an unsupported feature"
        );
    }

    /// `null` is an address test, so a pointer subject compares its pointer word.
    #[test]
    fn test_pattern_matches_null_on_a_pointer_subject_compares_the_address() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().pointer());
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &HirPattern::NullLiteral,
            PatternSubject::of_type(subject, &HirType::String),
            &mut bindings,
        )
        .expect("a null pattern on a pointer must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("icmp eq ptr"),
            "a null pattern must compare the pointer word with null"
        );
    }

    /// A payload with no bit pattern to spare carries its absence in a flag, so `null`
    /// reads the flag and never the payload.
    #[test]
    fn test_pattern_matches_null_on_a_tagged_pair_reads_the_present_flag() {
        let context = Context::new();
        let hir = HirProgram::default();
        let types = context.types();
        let payload = types.int(IntBits::B32).into();
        let pair = types.struct_of(&[types.bool().into(), payload], Packing::Padded);
        let (mut cg, subject) = probe_with_param(&context, &hir, pair);
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &HirPattern::NullLiteral,
            PatternSubject::of_type(subject, &HirType::Nullable(Box::new(HirType::I32))),
            &mut bindings,
        )
        .expect("a null pattern on a tagged pair must lower");
        let ir = finish_probe(&mut cg);

        assert!(ir.contains("extractvalue { i1, i32 } %0, 0"), "{ir}");
        assert!(ir.contains("xor i1"), "absent is the flag's negation: {ir}");
    }

    /// `null` on an integer subject is sema drift: the subject must be nullable.
    #[test]
    fn test_pattern_matches_null_on_an_integer_subject_is_refused_as_an_internal_error() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        let err = pattern_matches(
            &mut cg,
            &HirPattern::NullLiteral,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .err();

        assert_eq!(
            internal_refusal(err),
            msg::NULL_PATTERN_SCRUTINEE_NOT_PTR,
            "a null pattern on a non-pointer subject must name the broken invariant"
        );
    }

    /// `Foo {}` names no field, so it matches without reading the scrutinee: the
    /// empty list is taken before any pointer check.
    #[test]
    fn test_pattern_matches_empty_struct_pattern_matches_without_reading_the_subject() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();
        let pattern = HirPattern::Struct {
            class_id: TypeId::new(1),
            fields: Vec::new(),
        };

        let cond = pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("an empty struct pattern must lower");

        assert_eq!(
            cond.as_int().zero_extended(),
            Some(1),
            "an empty field list matches every subject"
        );
    }

    /// A field-listing struct pattern destructures a pointer; an integer subject is
    /// refused before any field is read.
    #[test]
    fn test_pattern_matches_struct_pattern_with_fields_refuses_a_non_pointer_subject() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();
        let pattern = HirPattern::Struct {
            class_id: TypeId::new(1),
            fields: vec![(FieldIndex::new(0), HirPattern::Wildcard)],
        };

        let err = pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .err();

        assert_eq!(
            internal_refusal(err),
            msg::STRUCT_PATTERN_SCRUTINEE_NOT_PTR,
            "a struct pattern over a non-pointer subject must name the broken invariant"
        );
    }

    /// A `CONST` pattern on an integer compares the subject with the constant's
    /// value at the match site.
    #[test]
    fn test_pattern_matches_const_eq_on_an_integer_compares_the_constant() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let pattern = HirPattern::ConstEq {
            value: Box::new(int_literal(5, HirType::I32)),
            scrutinee_nullable: false,
        };
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &pattern,
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("an integer const pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains("icmp eq i32"),
            "an integer const pattern must be an equality compare"
        );
    }

    /// A negative integer literal is sign-filled to the subject's width, so the
    /// compare holds the constant `-1`, not its unsigned 32-bit reading.
    #[test]
    fn test_pattern_matches_negative_int_literal_compares_the_sign_filled_constant() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();

        pattern_matches(
            &mut cg,
            &HirPattern::IntLiteral(-1),
            PatternSubject::of_type(subject, &HirType::I32),
            &mut bindings,
        )
        .expect("a negative integer literal pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains(", -1"),
            "a negative literal must compare against the signed constant -1"
        );
        assert!(
            !ir.contains("4294967295"),
            "a negative literal must not be zero-filled to the unsigned width"
        );
    }

    /// A `char` arm compares the scalar's code point, zero-filled above its bits.
    #[test]
    fn test_pattern_matches_char_literal_compares_its_code_point() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, subject) = probe_with_param(&context, &hir, context.types().int(IntBits::B32));
        let mut bindings = Vec::new();
        let letter = 'A';
        let code_point = u32::from(letter);

        pattern_matches(
            &mut cg,
            &HirPattern::CharLiteral(letter),
            PatternSubject::of_type(subject, &HirType::Char),
            &mut bindings,
        )
        .expect("a char literal pattern must lower");
        let ir = finish_probe(&mut cg);

        assert!(
            ir.contains(&format!(", {code_point}")),
            "a char arm must compare the subject with the literal's code point"
        );
    }
}
