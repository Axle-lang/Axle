//! Real-call lowering for `HirCallTarget::Builtin(id)`.
//!
//! The five builtins registered by
//! `axle_sema::hir_builder::builtins::BUILTIN_NAMES` get routed to
//! concrete LLVM calls:
//!
//! - `print` / `println` → `axle_printf_d/ld/f/s(fmt, arg)` — typed
//!   wrappers from `axle_runtime.lib` that mirror the AST codegen
//!   path (`codegen_print_builtin`). Using typed wrappers instead of
//!   raw `printf` keeps the linker satisfied without needing ucrt.lib
//!   in the search path. `println` appends `"\n"` via `axle_printf_0`.
//! - `exit` → extern FFI `__axle_stdlib_system_exit(i32) -> void`.
//! - `sleep` → extern FFI `__axle_stdlib_system_sleep(i64) -> void`.
//! - `now` → extern FFI `__axle_stdlib_system_now() -> i64`.
//!
//! Every extern declaration is idempotent: we look the function
//! up in the current module and reuse it, creating it once per
//! compilation unit.

use super::HirCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::{BuiltinId, HirExpr, HirType};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue};
use inkwell::AddressSpace;

/// Which builtin a `BuiltinId` refers to. Resolved by name via
/// `axle_hir::builtins::name_for` so reordering `BUILTIN_NAMES`
/// never silently breaks this match.
#[derive(Clone, Copy)]
enum Builtin {
    Print,
    Println,
    Exit,
    Sleep,
    Now,
}

fn classify(id: BuiltinId) -> Option<Builtin> {
    use axle_common::abi::fn_name;
    let name = axle_hir::builtins::name_for(id)?;
    if name == fn_name::PRINT {
        Some(Builtin::Print)
    } else if name == fn_name::PRINTLN {
        Some(Builtin::Println)
    } else if name == fn_name::EXIT {
        Some(Builtin::Exit)
    } else if name == fn_name::SLEEP {
        Some(Builtin::Sleep)
    } else if name == fn_name::NOW {
        Some(Builtin::Now)
    } else {
        None
    }
}

pub(super) fn lower_builtin_call<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let Some(which) = classify(id) else {
        return Err(internal_err(msg::builtin_id_out_of_range(id.0)));
    };
    match which {
        Builtin::Print => emit_print(cg, args, false),
        Builtin::Println => emit_print(cg, args, true),
        Builtin::Exit => emit_stdlib_system_call(cg, fn_name::EXIT, args),
        Builtin::Sleep => emit_stdlib_system_call(cg, fn_name::SLEEP, args),
        Builtin::Now => emit_stdlib_system_call(cg, fn_name::NOW, args),
    }
}

/// `print(a, b, …)` / `println(a, b, …)` — emit one typed
/// `axle_printf_*` call per argument (from `axle_runtime.lib`, which
/// removes the direct `printf` / ucrt.lib dependency). `println`
/// appends a final `\n` via `axle_printf_0`. Variadic by design —
/// zero-arg `print()` is a no-op and zero-arg `println()` just
/// emits the newline.
fn emit_print<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    args: &[HirExpr],
    append_newline: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    for arg in args {
        emit_print_arg(cg, arg)?;
    }
    if append_newline {
        let ptr_ty = cg.context.ptr_type(AddressSpace::default());
        let nl = intern_cstring(cg, "\n")?;
        let printf_0 = declare_axle_printf(cg, fn_name::PRINTF_0, &[ptr_ty.into()]);
        cg.builder
            .build_call(printf_0, &[nl.into()], labels::LL_PRINTLN_NL)?;
    }
    // print/println return void at the source level; HIR models the
    // call as having `Unit` type — represented by `cg.unit_placeholder()`
    // (an `i8 0`) so surrounding expression slots stay populated.
    Ok(cg.unit_placeholder())
}

/// Emit a single typed `axle_printf_*` call for one argument.
/// Shared between `print` and `println` so variadic calls produce
/// one call per arg.
fn emit_print_arg<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    arg: &HirExpr,
) -> Result<(), CodegenError> {
    let value = cg.lower_expr(arg)?;
    let ty = &arg.ty;
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let i32_ty = cg.context.i32_type();
    let i64_ty = cg.context.i64_type();
    let f64_ty = cg.context.f64_type();

    // Each arm produces (printf-spec, coerced-value). Coercions:
    // sub-i32 ints → sext i32; f32 → fpext f64; pointers →
    // ptrtoint i64. The (fmt-string, wrapper-symbol) pair comes
    // from `axle_common::abi::printf_spec` — single source of
    // truth for the printf family ABI.
    use axle_common::abi::printf_spec::{
        PrintfSpec, PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC, PRINTF_LD_SPEC, PRINTF_S_SPEC,
    };
    let (spec, call_val): (&PrintfSpec, BasicValueEnum) = match ty {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => {
            let v = match value {
                BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() < 32 => cg
                    .builder
                    .build_int_s_extend(iv, i32_ty, labels::LL_PRINT_SEXT)?
                    .into(),
                other => other,
            };
            (&PRINTF_D_SPEC, v)
        }
        HirType::I64 => (&PRINTF_LD_SPEC, value),
        HirType::F32 => {
            let v = match value {
                BasicValueEnum::FloatValue(fv) => cg
                    .builder
                    .build_float_ext(fv, f64_ty, labels::LL_PRINT_FPEXT)?
                    .into(),
                other => other,
            };
            (&PRINTF_F_SPEC, v)
        }
        HirType::F64 => (&PRINTF_F_SPEC, value),
        // Char is i32 in HIR (types.rs maps Char → i32).
        HirType::Char => (&PRINTF_CHAR_SPEC, value),
        // String is an opaque pointer to a C string in HIR.
        HirType::String => (&PRINTF_S_SPEC, value),
        // Class instances / borrows / nullable: ptrtoint so the typed
        // wrapper receives an i64, avoiding variadic-boundary UB.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_) => {
            let as_int = cg.builder.build_ptr_to_int(
                value.into_pointer_value(),
                i64_ty,
                labels::LL_PTR_INT,
            )?;
            (&PRINTF_LD_SPEC, as_int.into())
        }
        _ => {
            return Err(internal_err(format!(
                "print: unsupported HIR type {:?}",
                ty
            )))
        }
    };
    let fmt_ptr = intern_cstring(cg, spec.fmt)?;
    let fn_val = declare_axle_printf(
        cg,
        spec.symbol,
        &[ptr_ty.into(), call_val.get_type().into()],
    );
    cg.builder.build_call(
        fn_val,
        &[fmt_ptr.into(), call_val.into()],
        labels::LL_PRINT_CALL,
    )?;
    Ok(())
}

/// Declare (idempotently) a typed `axle_printf_*` function from
/// `axle_runtime.lib`. `params` must match the runtime signature:
/// `(i8* fmt, T arg) -> i32` (or just `(i8* fmt) -> i32` for `_0`).
fn declare_axle_printf<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    name: &str,
    params: &[BasicMetadataTypeEnum<'ctx>],
) -> FunctionValue<'ctx> {
    if let Some(f) = cg.module.get_function(name) {
        return f;
    }
    let fn_ty = cg.context.i32_type().fn_type(params, false);
    cg.module.add_function(name, fn_ty, None)
}

/// Intern a `\0`-terminated C string literal as a private
/// `GlobalValue` and return a pointer to its first byte.
fn intern_cstring<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    text: &str,
) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
    let global = cg.builder.build_global_string_ptr(text, labels::LL_CSTR)?;
    Ok(global.as_pointer_value())
}

/// `exit` / `sleep` / `now` — bind the matching
/// `__axle_stdlib_system_*` extern declaration and emit a call
/// with the expected LLVM signature. Fails if the argument count
/// or types don't match, so a sema regression surfaces
/// immediately at codegen.
fn emit_stdlib_system_call<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    short_name: &str,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let mangled = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(short_name);
    let fn_val = match cg.module.get_function(&mangled) {
        Some(f) => f,
        None => {
            let fn_ty = system_signature(cg, short_name)?;
            cg.module.add_function(&mangled, fn_ty, None)
        }
    };
    let mut lowered: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len());
    for a in args {
        lowered.push(cg.lower_expr(a)?.into());
    }
    let site = cg
        .builder
        .build_call(fn_val, &lowered, &labels::ll_system_call(short_name))?;
    // Audit L.4 (P-CG-07): `exit` / `sleep` legitimately return
    // void; `now` returns `i64`. Decide based on the system fn's
    // declared return type rather than silently falling back to
    // `unit_placeholder()` — that fallback hid a real bug-class
    // where `now` would lower to `i8 0` if LLVM ever failed to
    // surface the return value.
    if matches!(short_name, fn_name::EXIT | fn_name::SLEEP) {
        // Void return — call is purely for side effect.
        Ok(cg.unit_placeholder())
    } else {
        cg.call_basic_value(
            site,
            format!(
                "stdlib system fn `{}` returned void unexpectedly",
                short_name
            ),
        )
    }
}

fn system_signature<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    short_name: &str,
) -> Result<inkwell::types::FunctionType<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let i64_ty = cg.context.i64_type();
    let void_ty = cg.context.void_type();
    Ok(match short_name {
        s if s == fn_name::EXIT => {
            void_ty.fn_type(&[BasicMetadataTypeEnum::IntType(i32_ty)], false)
        }
        s if s == fn_name::SLEEP => {
            void_ty.fn_type(&[BasicMetadataTypeEnum::IntType(i64_ty)], false)
        }
        s if s == fn_name::NOW => i64_ty.fn_type(&[], false),
        other => return Err(internal_err(msg::no_system_signature(other))),
    })
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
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
        assert!(
            module.get_function(fn_name::PRINTF_0).is_some(),
            "println must still emit the trailing axle_printf_0('\\n')",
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
    fn exit_routes_to_stdlib_system_exit() {
        // fn f() : void { exit(0); }
        let zero = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(2, vec![zero], HirType::Unit)),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module
                .get_function(&stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::EXIT))
                .is_some(),
            "exit must declare the FFI symbol",
        );
    }

    #[test]
    fn now_returns_i64_from_stdlib_system_now() {
        // fn f() : i64 { return now(); }
        let call = call_builtin(4, vec![], HirType::I64);
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::I64));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(module
            .get_function(&stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::NOW))
            .is_some());
    }

    #[test]
    fn unknown_builtin_id_errors() {
        let call = call_builtin(99, vec![], HirType::Unit);
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(call), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "t").unwrap_err();
        // F-30: assert against the structured `Internal` variant +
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
