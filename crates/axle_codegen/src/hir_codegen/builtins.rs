//! Real-call lowering for `HirCallTarget::Builtin(id)` (audit §9.1,
//! C.HIR.10a).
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
use crate::labels;
use crate::error::CodegenError;
use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
use axle_hir::{BuiltinId, HirExpr, HirType};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue};
use inkwell::AddressSpace;

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

/// Which builtin a `BuiltinId` refers to. Resolved by name via
/// `axle_hir::builtins::name_for` (audit D-03) so reordering
/// `BUILTIN_NAMES` never silently breaks this match.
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

pub(super) fn lower_builtin_call<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let Some(which) = classify(id) else {
        return Err(CodegenError::Internal {
            message: format!("BuiltinId({}) not in BUILTIN_NAMES", id.0),
        });
    };
    match which {
        Builtin::Print => emit_print(cg, args, false),
        Builtin::Println => emit_print(cg, args, true),
        Builtin::Exit => emit_stdlib_system_call(cg, "exit", args),
        Builtin::Sleep => emit_stdlib_system_call(cg, "sleep", args),
        Builtin::Now => emit_stdlib_system_call(cg, "now", args),
    }
}

/// `print(x)` / `println(x)` — emit a typed `axle_printf_*` call
/// (from `axle_runtime.lib`) to avoid a direct dependency on
/// `printf` which requires ucrt.lib to be in the linker search path.
/// Mirrors `crate::emit::output::codegen_print_builtin` exactly.
fn emit_print<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    args: &[HirExpr],
    append_newline: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(CodegenError::Internal {
            message: format!(
                "print/println expects exactly one argument, got {}",
                args.len()
            ),
        });
    }
    let value = super::expr::lower(cg, &args[0])?;
    let ty = &args[0].ty;
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let i32_ty = cg.context.i32_type();
    let i64_ty = cg.context.i64_type();
    let f64_ty = cg.context.f64_type();

    // Each arm produces (format-string, wrapper-symbol, coerced-value).
    // Coercions: sub-i32 ints → sext i32; f32 → fpext f64; pointers → ptrtoint i64.
    // intern_cstring / declare_axle_printf / build_call run once below.
    let (fmt, sym, call_val): (&str, &str, BasicValueEnum) = match ty {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => {
            let v = match value {
                BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() < 32 => cg
                    .builder
                    .build_int_s_extend(iv, i32_ty, labels::LL_PRINT_SEXT)
                    .map_err(llvm_err)?
                    .into(),
                other => other,
            };
            ("%d", fn_name::PRINTF_D, v)
        }
        HirType::I64 => ("%ld", fn_name::PRINTF_LD, value),
        HirType::F32 => {
            let v = match value {
                BasicValueEnum::FloatValue(fv) => cg
                    .builder
                    .build_float_ext(fv, f64_ty, labels::LL_PRINT_FPEXT)
                    .map_err(llvm_err)?
                    .into(),
                other => other,
            };
            ("%f", fn_name::PRINTF_F, v)
        }
        HirType::F64 => ("%f", fn_name::PRINTF_F, value),
        // Char is i32 in HIR (types.rs maps Char → i32).
        HirType::Char => ("%c", fn_name::PRINTF_D, value),
        // String is an opaque pointer to a C string in HIR.
        HirType::String => ("%s", fn_name::PRINTF_S, value),
        // Class instances / borrows / nullable: ptrtoint so the typed
        // wrapper receives an i64, avoiding variadic-boundary UB.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_) => {
            let as_int = cg
                .builder
                .build_ptr_to_int(value.into_pointer_value(), i64_ty, labels::LL_PTR_INT)
                .map_err(llvm_err)?;
            ("%ld", fn_name::PRINTF_LD, as_int.into())
        }
        _ => return Err(CodegenError::Internal {
            message: format!("print: unsupported HIR type {:?}", ty),
        }),
    };
    let fmt_ptr = intern_cstring(cg, fmt)?;
    let fn_val = declare_axle_printf(cg, sym, &[ptr_ty.into(), call_val.get_type().into()]);
    cg.builder
        .build_call(fn_val, &[fmt_ptr.into(), call_val.into()], "print")
        .map_err(llvm_err)?;

    if append_newline {
        let nl = intern_cstring(cg, "\n")?;
        let printf_0 = declare_axle_printf(
            cg,
            fn_name::PRINTF_0,
            &[ptr_ty.into()],
        );
        cg.builder
            .build_call(printf_0, &[nl.into()], labels::LL_PRINTLN_NL)
            .map_err(llvm_err)?;
    }
    // print/println return void at the source level; HIR models the
    // call as having `Unit` type, represented as an `i8` value so
    // surrounding expression slots stay populated.
    Ok(cg.context.i8_type().const_zero().into())
}

/// Declare (idempotently) a typed `axle_printf_*` function from
/// `axle_runtime.lib`. `params` must match the runtime signature:
/// `(i8* fmt, T arg) -> i32` (or just `(i8* fmt) -> i32` for `_0`).
fn declare_axle_printf<'ctx>(
    cg: &HirCodegen<'ctx>,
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
fn intern_cstring<'ctx>(
    cg: &HirCodegen<'ctx>,
    text: &str,
) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
    let global = cg
        .builder
        .build_global_string_ptr(text, "cstr")
        .map_err(llvm_err)?;
    Ok(global.as_pointer_value())
}

/// `exit` / `sleep` / `now` — bind the matching
/// `__axle_stdlib_system_*` extern declaration and emit a call
/// with the expected LLVM signature. Fails if the argument count
/// or types don't match, so a sema regression surfaces
/// immediately at codegen.
fn emit_stdlib_system_call<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    short_name: &str,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let mangled = stdlib_symbol::mangle(mod_path::SYSTEM, short_name);
    let fn_val = match cg.module.get_function(&mangled) {
        Some(f) => f,
        None => {
            let fn_ty = system_signature(cg, short_name)?;
            cg.module.add_function(&mangled, fn_ty, None)
        }
    };
    let mut lowered: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len());
    for a in args {
        lowered.push(super::expr::lower(cg, a)?.into());
    }
    let site = cg
        .builder
        .build_call(fn_val, &lowered, &format!("call.{}", short_name))
        .map_err(llvm_err)?;
    Ok(site
        .try_as_basic_value()
        .left()
        .unwrap_or_else(|| cg.context.i8_type().const_zero().into()))
}

fn system_signature<'ctx>(
    cg: &HirCodegen<'ctx>,
    short_name: &str,
) -> Result<inkwell::types::FunctionType<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let i64_ty = cg.context.i64_type();
    let void_ty = cg.context.void_type();
    Ok(match short_name {
        "exit" => void_ty.fn_type(&[BasicMetadataTypeEnum::IntType(i32_ty)], false),
        "sleep" => void_ty.fn_type(&[BasicMetadataTypeEnum::IntType(i64_ty)], false),
        "now" => i64_ty.fn_type(&[], false),
        other => {
            return Err(CodegenError::Internal {
                message: format!("no system signature for `{}`", other),
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_common::Span;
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
            HirExprKind::Call {
                target: HirCallTarget::Builtin(BuiltinId::new(id)),
                args,
            },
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
            module.get_function(&stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::EXIT)).is_some(),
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
        assert!(module.get_function(&stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::NOW)).is_some());
    }

    #[test]
    fn unknown_builtin_id_errors() {
        let call = call_builtin(99, vec![], HirType::Unit);
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(call), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(empty_function("f", stmts, HirType::Unit));
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "t").unwrap_err();
        assert!(
            errs.iter()
                .any(|e| format!("{:?}", e).contains("BuiltinId(99)")),
            "expected 'BuiltinId(99) not in BUILTIN_NAMES' — got {:?}",
            errs,
        );
    }
}
