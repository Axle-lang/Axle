//! Real-call lowering for `HirCallTarget::Builtin(id)`.
//!
//! Each entry in `axle_hir::builtins::BUILTIN_NAMES` routes
//! through this dispatcher to a concrete LLVM lowering:
//!
//! - `__print` / `__println` — reachable only through
//!   `Console.print` / `Console.println` method dispatch (see
//!   `axle_sema::method_call`). Lower to typed `axle_printf_*`
//!   wrappers (see [`print`]). Sub-i32 ints sext to i32, `f32`
//!   promotes to `f64`, pointer kinds go through `ptrtoint i64`
//!   so the variadic boundary stays well-defined.
//! - `abs` — synthesised by sema's peephole over `srem`; lowers
//!   to `@llvm.abs.iN`.
//! - SIMD i8x16 / bit-counting / string-byte / hash-key
//!   intrinsics — each forwards to a per-area helper module.
//!
//! Every extern declaration is idempotent: the helpers look the
//! function up in the current module and reuse it, creating it
//! once per compilation unit.

mod bits;
mod hash;
mod print;
mod simd;
mod strings;

pub(in crate::hir_codegen) use hash::emit_hash_seed_init;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_common::abi::fn_name;
use axle_hir::{BuiltinId, HirExpr};
use inkwell::values::BasicValueEnum;

/// Which builtin a `BuiltinId` refers to. Resolved by name via
/// `axle_hir::builtins::name_for` so reordering `BUILTIN_NAMES`
/// never silently breaks this match.
#[derive(Clone, Copy)]
enum Builtin {
    Print,
    Println,
    /// `abs(x)` — synthesised by sema's `transforms::peephole::run`
    /// from the `let v = x % c; if v < 0 { v = -v; }` shape, lowered
    /// here to `@llvm.abs.iN`.
    Abs,
    /// SIMD vector intrinsics — bare-name builtins backing the
    /// `i8x16` SwissTable probing loop. Each lowers to a single
    /// LLVM vector instruction.
    SimdLoadI8x16,
    SimdSplatI8x16,
    SimdEqI8x16,
    SimdMovemaskI8x16,
    /// `__hash_key(k) : i64` — static dispatch from a generic
    /// key's compile-time type to the right ahash backend (see
    /// `builtins::hash`).
    HashKey,
    /// `cttz_i32` / `cttz_i64` — count trailing zeros, lowered to
    /// `@llvm.cttz` (one `tzcnt` on x86 BMI1).
    CttzI32,
    CttzI64,
    /// `ctlz_i32` / `ctlz_i64` — count leading zeros (`@llvm.ctlz`).
    CtlzI32,
    CtlzI64,
    /// `popcnt_i32` / `popcnt_i64` — bit population count
    /// (`@llvm.ctpop`).
    PopcntI32,
    PopcntI64,
    /// `__string_byte_at(s, i) : i32` / `__string_byte_len(s) : i64`
    /// — inline byte-level accessors over an `AxleString` ptr. No
    /// FFI. Reserved-prefix names so user code can't reach them by
    /// bare name; reached from stdlib hash sources only.
    StringByteAt,
    StringByteLen,
}

fn classify(id: BuiltinId) -> Option<Builtin> {
    let name = axle_hir::builtins::name_for(id)?;
    if name == fn_name::PRINT {
        Some(Builtin::Print)
    } else if name == fn_name::PRINTLN {
        Some(Builtin::Println)
    } else if name == fn_name::ABS {
        Some(Builtin::Abs)
    } else if name == fn_name::SIMD_LOAD_I8X16 {
        Some(Builtin::SimdLoadI8x16)
    } else if name == fn_name::SIMD_SPLAT_I8X16 {
        Some(Builtin::SimdSplatI8x16)
    } else if name == fn_name::SIMD_EQ_I8X16 {
        Some(Builtin::SimdEqI8x16)
    } else if name == fn_name::SIMD_MOVEMASK_I8X16 {
        Some(Builtin::SimdMovemaskI8x16)
    } else if name == fn_name::HASH_KEY {
        Some(Builtin::HashKey)
    } else if name == fn_name::CTTZ_I32 {
        Some(Builtin::CttzI32)
    } else if name == fn_name::CTTZ_I64 {
        Some(Builtin::CttzI64)
    } else if name == fn_name::CTLZ_I32 {
        Some(Builtin::CtlzI32)
    } else if name == fn_name::CTLZ_I64 {
        Some(Builtin::CtlzI64)
    } else if name == fn_name::POPCNT_I32 {
        Some(Builtin::PopcntI32)
    } else if name == fn_name::POPCNT_I64 {
        Some(Builtin::PopcntI64)
    } else if name == fn_name::STRING_BYTE_AT {
        Some(Builtin::StringByteAt)
    } else if name == fn_name::STRING_BYTE_LEN {
        Some(Builtin::StringByteLen)
    } else {
        None
    }
}

pub(super) fn lower_builtin_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let Some(which) = classify(id) else {
        return Err(internal_err(msg::builtin_id_out_of_range(id.0)));
    };
    match which {
        Builtin::Print => print::lower_print(cg, args, false),
        Builtin::Println => print::lower_print(cg, args, true),
        Builtin::Abs => lower_abs(cg, args),
        Builtin::SimdLoadI8x16 => simd::lower_load_i8x16(cg, args),
        Builtin::SimdSplatI8x16 => simd::lower_splat_i8x16(cg, args),
        Builtin::SimdEqI8x16 => simd::lower_eq_i8x16(cg, args),
        Builtin::SimdMovemaskI8x16 => simd::lower_movemask_i8x16(cg, args),
        Builtin::HashKey => hash::lower_hash_key(cg, args),
        Builtin::CttzI32 => bits::lower_cttz_i32(cg, args),
        Builtin::CttzI64 => bits::lower_cttz_i64(cg, args),
        Builtin::CtlzI32 => bits::lower_ctlz_i32(cg, args),
        Builtin::CtlzI64 => bits::lower_ctlz_i64(cg, args),
        Builtin::PopcntI32 => bits::lower_popcnt_i32(cg, args),
        Builtin::PopcntI64 => bits::lower_popcnt_i64(cg, args),
        Builtin::StringByteAt => strings::lower_string_byte_at(cg, args),
        Builtin::StringByteLen => strings::lower_string_byte_len(cg, args),
    }
}

/// `abs(x)` → `@llvm.abs.iN` with `is_int_min_poison = false`. The
/// peephole that synthesises this builtin only fires for `srem` with
/// a positive literal divisor, so the result range
/// `[-(c-1), c-1]` never reaches `INT_MIN` and the poison flag is
/// trivially safe — same justification as the retired
/// codegen-side `srem_abs_peephole`.
fn lower_abs<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::BUILTIN_ABS_ARITY));
    }
    let lowered = cg.lower_expr(&args[0])?;
    let int_v = lowered.into_int_value();
    let int_ty = int_v.get_type();
    let intrinsic_name = match int_ty.get_bit_width() {
        8 => "llvm.abs.i8",
        16 => "llvm.abs.i16",
        32 => "llvm.abs.i32",
        64 => "llvm.abs.i64",
        _ => return Err(internal_err(msg::SREM_ABS_UNSUPPORTED_TY)),
    };
    let bool_ty = cg.context.bool_type();
    let fn_ty = int_ty.fn_type(&[int_ty.into(), bool_ty.into()], false);
    let func = cg.declare_runtime_fn(intrinsic_name, fn_ty);
    let is_int_min_poison = bool_ty.const_zero();
    let site = cg.mcg.builder.build_call(
        func,
        &[int_v.into(), is_int_min_poison.into()],
        crate::labels::LL_SREM,
    )?;
    let v = super::ctx::llvm_helpers::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::LLVM_ABS_NO_VALUE))?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir::{
        BuiltinId, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn sp() -> Span {
        Span::dummy()
    }

    fn empty_function(name: &str, body: Vec<HirStmt>, ret: HirType) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(body, sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
            link_name: None,
        }
    }

    fn call_builtin(id: u32, args: Vec<HirExpr>, ret: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ret,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Builtin(BuiltinId::new(id)),
                args,
            }),
        )
    }

    #[test]
    fn println_i32_emits_printf_and_newline() {
        // fn f() : void { println(42); }
        let int42 = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(1, vec![int42], HirType::Unit)),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.get_function(fn_name::PRINTF_D).is_some(),
            "println must declare axle_printf_d",
        );
    }

    /// Regression: `println(1, "two", 3.0)` must emit one typed
    /// `axle_printf_*` call per arg and close with
    /// `axle_printf_0("\n")`.
    #[test]
    fn println_variadic_emits_one_printf_per_arg() {
        let int1 = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let s = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(axle_hir::StringId::new(0)),
        );
        let f = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(3.5),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(1, vec![int1, s, f], HirType::Unit)),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.strings.push("two".into());
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        // All three typed wrappers must be referenced: i32, string, f64.
        assert!(module.get_function(fn_name::PRINTF_D).is_some());
        assert!(module.get_function(fn_name::PRINTF_S).is_some());
        assert!(module.get_function(fn_name::PRINTF_F).is_some());
        // The trailing newline is folded into the LAST arg's fmt
        // string ("%f\n"), so the standalone axle_printf_0("\n")
        // call is gone — saves one libc call per println-with-args.
        assert!(
            module.get_function(fn_name::PRINTF_0).is_none(),
            "trailing newline must be folded into the last arg's fmt",
        );
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains(r"%f\0A"),
            "last arg's fmt must embed `\\n` (0x0A) — IR was:\n{}",
            ir,
        );
    }

    /// Zero-arg `println()` still emits the trailing newline.
    #[test]
    fn println_no_args_only_newline() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(1, vec![], HirType::Unit)),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.get_function(fn_name::PRINTF_0).is_some(),
            "bare println() must emit axle_printf_0('\\n')",
        );
        assert!(
            module.get_function(fn_name::PRINTF_D).is_none(),
            "no typed printers for zero args",
        );
    }

    #[test]
    fn unknown_builtin_id_errors() {
        let call = call_builtin(99, vec![], HirType::Unit);
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(call), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "t").unwrap_err();
        // Assert against the structured `Internal` variant +
        // its message text, not a `format!("{:?}", e)` Debug round-trip.
        // The original test would silently keep passing if the
        // CodegenError variant rename, since `{:?}` re-emits whatever
        // shape Debug gave it.
        assert!(
            errs.iter().any(|e| matches!(
                e,
                crate::error::CodegenError::Internal { message } if message.contains("BuiltinId(99)")
            )),
            "expected an Internal CodegenError mentioning BuiltinId(99) — got {:?}",
            errs,
        );
    }
}
