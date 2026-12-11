//! Unit tests of the `sortkey` module.

use axle_common::abi::fn_name;
use axle_diagnostics::Span;
use axle_hir_core::ids::{BuiltinId, HirNodeId, StringId};
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::CodegenError;
use crate::test_support::fn_from_stmts;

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
        HirExprKind::Call(axle_hir::expr::HirCallExpr {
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

/// Error case: `sortKey()` with zero args must surface a
/// typed internal error (arity mismatch), never panic on `args[0]`.
#[test]
fn test_sort_key_wrong_arity_errors() {
    let call = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::Call(axle_hir::expr::HirCallExpr {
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
            let mixed_zeros = a == 0.0 && b == 0.0 && a.is_sign_negative() != b.is_sign_negative();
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
