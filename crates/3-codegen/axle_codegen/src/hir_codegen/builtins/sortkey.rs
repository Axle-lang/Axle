//! `sortKey(x) : i64` — an order-preserving radix key, static-dispatched
//! from the operand's compile-time type.
//!
//! Sibling of `compare` (`cmp3.rs`): where `compare` yields a three-way
//! ordering, `sortKey` yields an unsigned `i64` whose **plain unsigned
//! byte order reproduces the type's total order** — exactly `compare`'s
//! order. This is the single primitive the pure-Axle LSD radix `sort()`
//! fast path keys on: one generic radix body extracts bytes from
//! `sortKey(element)` for every radix-eligible `T`.
//!
//! Dispatched here at codegen rather than in sema for the same reason as
//! `compare` / `hash_key`: the generic sort body is type-checked once
//! against `TypeParam(0)` then substituted, so the key transform resolves
//! to the right backend at lowering time from `args[0].ty` (concrete
//! after sema's instantiation pass).
//!
//! | operand type            | key                                              |
//! |-------------------------|--------------------------------------------------|
//! | `i8`..`i64`             | sign-extend to `i64`, flip bit 63 (signed→unsigned order) |
//! | `u8`..`u64` / `bool` / `char` | zero-extend to `i64` (already unsigned)    |
//! | `f32` / `f64`           | NaN-last order-preserving bit transform          |
//!
//! **Signed integers.** Flipping the sign bit maps `[i64::MIN, i64::MAX]`
//! monotonically onto `[0, u64::MAX]`, so the unsigned byte order matches
//! the signed value order. Narrower ints sign-extend first, preserving
//! their signed order in the wider space.
//!
//! **Floats.** The standard order-preserving transform: negative floats
//! flip all bits (reversing their bit order so more-negative sorts
//! lower), positive floats flip only the sign bit (so they sort above
//! every negative). Any `NaN` is forced to the maximum key so it sorts
//! **after** every non-NaN value — matching `compare`'s NaN-last total
//! order (a negative-signed NaN's natural transform would otherwise sort
//! first). `f32` keys occupy the low 32 bits; a NaN maps to `0xFFFF_FFFF`
//! so it stays the largest among them.
//!
//! A `string` / `User(_)` / non-scalar operand has no radix key. It is
//! never *sorted* by radix — `ArrayList<T>.sort()` routes those to the
//! comparison introsort via a `match type T` — but the radix method is
//! still monomorphised for every `T` (a synthesised stdlib class emits one
//! function per method regardless of which arm calls it), so `sortKey`
//! must be **total** to keep that dead code compilable. For a non-radix
//! operand it aborts, then yields a `0` no execution reads.
//!
//! **Why an abort and not a neutral key.** Both compile. A neutral key would
//! rest its harmlessness entirely on `ArrayList<T>.sort()`'s `match type T`
//! never sending a non-radix `T` down the radix path: should one arrive, every
//! element keys to `0`, each LSD pass becomes a no-op, and the call answers
//! with an unsorted list and no error. The abort turns that routing regression
//! into a diagnostic on the first element, at no cost to a program whose
//! routing is right — the call is never reached there.

use axle_common::{abi, IntBits};
use axle_hir::{HirExpr, HirType, ScalarSignedness};

use axle_codegen_kernel::compare::{FloatCmp, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Value};
use axle_codegen_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::labels;

/// Lower `sortKey(x) : i64` to an order-preserving unsigned key.
///
/// # Errors
/// Returns a typed [`CodegenError`] on a non-radix-eligible operand type
/// or an IR-assembly failure.
pub(super) fn lower_sort_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Arity (one operand) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(1)` check before this lowering runs. `peel_ownership`
    // is the shared ownership-peel predicate (identical ABI to the bare
    // value), the same peel `compare` / `hash_key` apply.
    let arg_ty = args[0].ty.peel_ownership();
    let v = cg.lower_expr(&args[0])?;
    match arg_ty {
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64 => int_key(cg, v, arg_ty.scalar_signedness()),
        // Neither is an integer by `int_kind`, so each names its own
        // witness: both are non-negative by construction.
        HirType::Bool | HirType::Char => int_key(cg, v, ScalarSignedness::Unsigned),
        HirType::F64 => float64_key(cg, v),
        HirType::F32 => float32_key(cg, v),
        // No radix order: the abort documents a routing regression. Variants
        // are named so a new `HirType` must pick a side.
        HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => non_radix_key(cg),
    }
}

/// The key of an operand with no radix order: an abort naming the routing
/// that should have kept it away, then a `0` no execution reads.
///
/// `axle_panic_msg` is not `noreturn` to LLVM, so the block stays open and the
/// IR the call site emits after the key still has somewhere to go.
fn non_radix_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<Value<'ctx>, CodegenError> {
    let msg_ptr = cg.panic_message_ptr(abi::SORT_KEY_NON_RADIX_MSG)?;
    RuntimeCall::new(cg, abi::symbol::PANIC_MSG)
        .arg(msg_ptr.as_c_arg())
        .build(labels::LL_SORT_KEY_NON_RADIX_ABORT)?;
    Ok(cg.ir().const_i64(0).into())
}

/// Integer → the order-preserving `i64` key radix sort compares by unsigned
/// magnitude.
///
/// One operation with two steps, each read off the same witness: widen to
/// `i64` the way `signedness` says (`sext` keeps a signed value's meaning,
/// `zext` keeps an unsigned one's), then map the result's ordering onto
/// unsigned ordering. A signed value needs its sign bit flipped for that —
/// it moves `i64::MIN..-1` below `0..i64::MAX` instead of above. An unsigned
/// value is already ordered by its bits, and flipping would sort the top
/// half of `u64` below the bottom half, which is the very bug the flip fixes
/// for signed values.
fn int_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let a = downcast::expect_int(v, msg::SORTKEY_INTEGER_OPERAND_LOWERS_TO_AN_INT)?;
    let wide = cg.match_int_width(a, i64_ty, signedness)?;
    if !signedness.is_signed() {
        return Ok(wide.into());
    }
    let sign_bit = cg.ir().const_u64(1u64 << 63);
    Ok(cg.ir().xor(wide, sign_bit, labels::LL_NOOP)?.into())
}

/// `f64` → order-preserving `i64` key, NaN last.
fn float64_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let f = downcast::expect_float(v, msg::SORTKEY_FLOAT_OPERAND_LOWERS_TO_A_FLOAT)?;
    let bits = cg.ir().bit_cast(f, i64_ty, labels::LL_NOOP)?;
    let transformed = order_preserving(cg, bits, 63)?;
    // Any NaN → maximum key, so every NaN sorts after every non-NaN
    // (matching `compare`'s NaN-last order). `fcmp uno x, x` is true iff x
    // is NaN.
    let is_nan = cg
        .ir()
        .float_compare(FloatCmp::IsNan, f, f, labels::LL_NOOP)?;
    let all_ones = i64_ty.const_all_ones();
    let key = cg
        .ir()
        .select(is_nan, all_ones, transformed, labels::LL_NOOP)?;
    Ok(key.into())
}

/// `f32` → order-preserving 32-bit key zero-extended into `i64`, NaN last.
fn float32_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i32_ty = cg.types().int(IntBits::B32);
    let i64_ty = cg.types().int(IntBits::B64);
    let f = downcast::expect_float(v, msg::SORTKEY_FLOAT_OPERAND_LOWERS_TO_A_FLOAT)?;
    let bits = cg.ir().bit_cast(f, i32_ty, labels::LL_NOOP)?;
    let transformed = order_preserving(cg, bits, 31)?;
    let wide = cg.ir().int_z_extend(transformed, i64_ty, labels::LL_NOOP)?;
    let is_nan = cg
        .ir()
        .float_compare(FloatCmp::IsNan, f, f, labels::LL_NOOP)?;
    // f32 keys live in the low 32 bits, so a NaN maps to `0xFFFF_FFFF` to
    // stay the largest among them.
    let nan_key = cg.ir().const_u64(0xFFFF_FFFF);
    let key = cg.ir().select(is_nan, nan_key, wide, labels::LL_NOOP)?;
    Ok(key.into())
}

/// The order-preserving float bit transform on an `N`-bit integer bit
/// pattern (`sign_pos = N - 1`): negatives flip all bits, positives flip
/// only the sign bit. `mask = (bits >>a sign_pos) | signbit`, key = bits ^ mask.
fn order_preserving<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bits: Int<'ctx>,
    sign_pos: u64,
) -> Result<Int<'ctx>, CodegenError> {
    let ty = bits.repr();
    let shift = cg.ir().const_bits(ty, sign_pos, SignFill::Zeroed);
    // Arithmetic shift: all-ones when the sign bit is set (negative), all
    // zeros otherwise.
    let spread = cg
        .ir()
        .right_shift(bits, shift, Signedness::Signed, labels::LL_NOOP)?;
    let sign_bit = cg.ir().const_bits(ty, 1u64 << sign_pos, SignFill::Zeroed);
    let mask = cg.ir().or(spread, sign_bit, labels::LL_NOOP)?;
    Ok(cg.ir().xor(bits, mask, labels::LL_NOOP)?)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir::{
        builtins, BuiltinId, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType, StringId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::hir_codegen::compile_hir_to_module;
    use crate::hir_codegen::test_support::fn_from_stmts;

    fn sp() -> Span {
        Span::dummy()
    }

    fn builtin_id(name: &str) -> u32 {
        builtins::id_for(name)
            .expect("builtin name must resolve to an id")
            .0
    }

    /// A `HirCallExpr` to the builtin `name`, answering `ret`.
    fn builtin_call(name: &str, ret: HirType, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ret,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Builtin(BuiltinId::new(builtin_id(name))),
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn call_sort_key(arg: HirExpr) -> HirExpr {
        builtin_call(fn_name::SORT_KEY, HirType::I64, vec![arg])
    }

    /// Compile `fn f() : ret { return call; }` and return the emitted IR.
    /// The call's operands are literals in every case, so the whole lowering
    /// folds at IR-build time into a single `ret iN <k>` LLVM's constant
    /// folder can prove — a stronger check than matching instruction text,
    /// since a wrong sign-bit / mask constant changes the folded value.
    fn compile_returning(call: HirExpr, ret: HirType) -> String {
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", ret, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("the builtin must compile");
        module.verify().expect("emitted IR must verify");
        module.ir_text()
    }

    fn compile_sort_key_returning(arg: HirExpr) -> String {
        compile_returning(call_sort_key(arg), HirType::I64)
    }

    /// The constant a fully-folded `return` emits, read back from the IR text.
    fn folded_int(ir: &str) -> i128 {
        ir.lines()
            .find_map(|line| line.trim().strip_prefix("ret i"))
            .and_then(|rest| rest.split_whitespace().last())
            .expect("a folded call emits a `ret iN <k>`")
            .parse()
            .expect("the returned constant is an integer literal")
    }

    /// `sortKey(v)` as the unsigned `i64` key radix sort compares by.
    fn sort_key_bits(v: f64) -> u64 {
        let ir = compile_returning(
            builtin_call(fn_name::SORT_KEY, HirType::I64, vec![float_lit(v)]),
            HirType::I64,
        );
        folded_int(&ir) as i64 as u64
    }

    /// `compare(a, b)` as its `{-1, 0, +1}` result.
    fn compare_of(a: f64, b: f64) -> i32 {
        let ir = compile_returning(
            builtin_call(
                fn_name::COMPARE,
                HirType::I32,
                vec![float_lit(a), float_lit(b)],
            ),
            HirType::I32,
        );
        folded_int(&ir) as i32
    }

    fn int_lit(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(v))
    }

    /// A signed `i32` key sign-extends to `i64` then flips bit 63:
    /// `sortKey(-1) == sext(-1) ^ (1<<63) == 0x7FFF...FFFF == i64::MAX`
    /// — the largest key, matching "-1 sorts near the top of the signed
    /// range mapped onto unsigned order".
    #[test]
    fn test_sort_key_i32_negative_one_folds_to_i64_max() {
        let ir = compile_sort_key_returning(int_lit(HirType::I32, -1));
        assert!(
            ir.contains("ret i64 9223372036854775807"),
            "sortKey(-1 : i32) must fold to i64::MAX — IR:\n{ir}"
        );
    }

    /// `sortKey(0 : i32) == 0 ^ (1<<63) == i64::MIN` — the smallest key,
    /// so `0` sorts below every negative-flipped-to-large key and above
    /// nothing, anchoring the signed→unsigned order-preserving map.
    #[test]
    fn test_sort_key_i32_zero_folds_to_i64_min() {
        let ir = compile_sort_key_returning(int_lit(HirType::I32, 0));
        assert!(
            ir.contains("ret i64 -9223372036854775808"),
            "sortKey(0 : i32) must fold to i64::MIN — IR:\n{ir}"
        );
    }

    /// `bool` is already unsigned — `sortKey(true)` must zero-extend to
    /// plain `1`, NOT route through the signed sign-flip transform (which
    /// would instead produce `i64::MIN + 1`).
    #[test]
    fn test_sort_key_bool_true_zero_extends_to_one() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let ir = compile_sort_key_returning(arg);
        assert!(
            ir.contains("ret i64 1"),
            "sortKey(true) must fold to plain 1 (zero-extend, no sign flip) — IR:\n{ir}"
        );
    }

    /// `char` is already unsigned — `sortKey('A')` (codepoint 65) must
    /// zero-extend to plain `65`.
    #[test]
    fn test_sort_key_char_zero_extends_to_codepoint() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Char,
            HirExprKind::CharLiteral('A'),
        );
        let ir = compile_sort_key_returning(arg);
        assert!(
            ir.contains("ret i64 65"),
            "sortKey('A') must fold to its bare codepoint 65 — IR:\n{ir}"
        );
    }

    fn float_lit(v: f64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(v),
        )
    }

    /// `sortKey(1.0 : f64)` — a positive float flips only the sign bit;
    /// the exact folded key locks the order-preserving transform's
    /// constant (a wrong shift amount or mask would fold to a different
    /// value here).
    #[test]
    fn test_sort_key_f64_positive_folds_to_expected_key() {
        let ir = compile_sort_key_returning(float_lit(1.0));
        assert!(
            ir.contains("ret i64 -4616189618054758400"),
            "sortKey(1.0) must fold to the order-preserving key for 1.0 — IR:\n{ir}"
        );
    }

    /// `sortKey(-1.0 : f64)` — a negative float flips every bit. Locks
    /// the negative-float branch's constant distinctly from the
    /// positive-float case above (a copy-paste of the positive branch's
    /// mask would collapse the two to the same key).
    #[test]
    fn test_sort_key_f64_negative_folds_to_expected_key() {
        let ir = compile_sort_key_returning(float_lit(-1.0));
        assert!(
            ir.contains("ret i64 4616189618054758399"),
            "sortKey(-1.0) must fold to the order-preserving key for -1.0 — IR:\n{ir}"
        );
        // The two keys must also respect the total order sortKey promises:
        // -1.0 sorts before 1.0, so its unsigned key must be smaller.
        assert!(4616189618054758399u64 < (-4616189618054758400i64) as u64);
    }

    /// Any `f64` NaN must fold to the maximum `i64` key (`-1` as two's
    /// complement, i.e. all bits set) so every NaN sorts after every
    /// non-NaN value — matching `compare`'s NaN-last order. A plain
    /// order-preserving transform (no NaN special-case) would instead
    /// fold a negative-signed NaN's bit pattern to a small key.
    #[test]
    fn test_sort_key_f64_nan_folds_to_all_ones() {
        let ir = compile_sort_key_returning(float_lit(f64::NAN));
        assert!(
            ir.contains("ret i64 -1"),
            "sortKey(NaN) must fold to all-ones (i64 -1, the maximum unsigned key) — IR:\n{ir}"
        );
    }

    /// `sortKey` on a non-radix-eligible operand (here `string`) still
    /// compiles — the radix body is emitted for every `T` — and aborts if it
    /// is ever reached, rather than handing the radix sort a key that sorts
    /// nothing.
    #[test]
    fn test_sort_key_non_radix_type_aborts() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Return(Some(call_sort_key(arg))),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.strings.push("x".into());
        hir.push_function(fn_from_stmts("f", HirType::I64, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("sortKey(string) must compile");
        module.verify().expect("emitted IR must verify");
        let ir = module.ir_text();
        assert!(
            ir.contains("call void @axle_panic_msg("),
            "sortKey on a non-radix type must abort, not yield a key — IR:\n{ir}"
        );
        assert!(
            ir.contains("has no radix key"),
            "the abort must name the routing that failed — IR:\n{ir}"
        );
    }

    /// Error case (CONV-033): `sortKey()` with zero args must surface a
    /// typed internal error (arity mismatch), never panic on `args[0]`.
    #[test]
    fn test_sort_key_wrong_arity_errors() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Builtin(BuiltinId::new(builtin_id(fn_name::SORT_KEY))),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", HirType::I64, stmts));
        let ctx = Context::new();
        let errs =
            compile_hir_to_module(&hir, &ctx, "t").expect_err("sortKey() with no args must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "sortKey arity mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    /// `compare` and `sortKey` are contracted to describe the same total order
    /// over `f64`: a radix sort keyed by `sortKey` must order two elements the
    /// way `compare` would. They agree on every pair **except** the two signed
    /// zeros — `compare` follows IEEE equality and calls `-0.0` and `+0.0`
    /// equal, while the radix key separates them (`-0.0` keys below `+0.0`).
    /// The divergence is harmless — the two zeros carry an equal value and
    /// their keys are adjacent — and this test pins it so a change to either
    /// primitive that widened it, or that lost the ordering elsewhere, goes
    /// red here.
    #[test]
    fn test_sort_key_and_compare_agree_on_the_float_order() {
        let values = [
            f64::NEG_INFINITY,
            -1.0,
            -0.0,
            0.0,
            1.0,
            f64::INFINITY,
            f64::NAN,
        ];
        for &a in &values {
            for &b in &values {
                let key_a = sort_key_bits(a);
                let key_b = sort_key_bits(b);
                let cmp = compare_of(a, b);
                let mixed_zeros =
                    a == 0.0 && b == 0.0 && a.is_sign_negative() != b.is_sign_negative();
                if mixed_zeros {
                    assert_eq!(cmp, 0, "compare({a}, {b}) must follow IEEE equality");
                    assert_ne!(key_a, key_b, "the two zeros must key apart");
                    // `-0.0` keys below `+0.0`, whichever side it is on.
                    let (neg_zero_key, pos_zero_key) = if a.is_sign_negative() {
                        (key_a, key_b)
                    } else {
                        (key_b, key_a)
                    };
                    assert!(neg_zero_key < pos_zero_key, "-0.0 must key below +0.0");
                    continue;
                }
                let key_ord = match key_a.cmp(&key_b) {
                    core::cmp::Ordering::Less => -1,
                    core::cmp::Ordering::Equal => 0,
                    core::cmp::Ordering::Greater => 1,
                };
                assert_eq!(
                    cmp, key_ord,
                    "compare({a}, {b}) and the sortKey order disagree"
                );
            }
        }
    }
}
