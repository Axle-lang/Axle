//! Real-call lowering for `HirCallTarget::Builtin(id)` (audit §9.1,
//! C.HIR.10a).
//!
//! The five builtins registered by
//! `axle_sema::hir_builder::builtins::BUILTIN_NAMES` get routed to
//! concrete LLVM calls:
//!
//! - `print` / `println` → `printf("%…", arg[, …])` — matches the
//!   legacy `codegen_print_builtin` to keep user-visible output
//!   identical across the AST and HIR codegen paths. Format string
//!   depends on the argument type (`%d`, `%ld`, `%f`, `%s`, …).
//!   `println` appends a `"\n"` via a second `printf` call.
//! - `exit` → extern FFI `__axle_stdlib_system_exit(i32) -> void`.
//! - `sleep` → extern FFI `__axle_stdlib_system_sleep(i64) -> void`.
//! - `now` → extern FFI `__axle_stdlib_system_now() -> i64`.
//!
//! Every extern declaration is idempotent: we look the function
//! up in the current module and reuse it, creating it once per
//! compilation unit.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_common::abi::stdlib_symbol;
use axle_hir::{BuiltinId, HirExpr, HirType};
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum};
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

/// `print(x)` / `println(x)` — emit a `printf` call with a format
/// string derived from the HIR type of the argument. Mirrors the
/// legacy `codegen_print_builtin` behaviour (see
/// `crate::emit::output::codegen_print_builtin`) so user-visible
/// output is byte-identical between the AST and HIR codegens.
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
    let fmt = format_for(&args[0].ty).ok_or_else(|| CodegenError::Internal {
        message: format!("print: no printf format for HIR type {:?}", args[0].ty),
    })?;
    let fmt_ptr = intern_cstring(cg, fmt)?;
    let printf = declare_variadic_printf(cg);
    cg.builder
        .build_call(
            printf,
            &[fmt_ptr.into(), coerce_print_arg(cg, value)],
            "print",
        )
        .map_err(llvm_err)?;
    if append_newline {
        let nl = intern_cstring(cg, "\n")?;
        cg.builder
            .build_call(printf, &[nl.into()], "println.nl")
            .map_err(llvm_err)?;
    }
    // print/println return void at the source level; HIR models the
    // call as having `Unit` type, represented as an `i8` value so
    // surrounding expression slots stay populated.
    Ok(cg.context.i8_type().const_zero().into())
}

/// Map a HIR argument type to the printf format specifier used by
/// the legacy codegen — keeps behaviour identical so A/B
/// comparisons (C.HIR.11) diff cleanly.
fn format_for(ty: &HirType) -> Option<&'static str> {
    Some(match ty {
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => "%d",
        HirType::I64 => "%ld",
        HirType::F32 | HirType::F64 => "%f",
        HirType::Char => "%c",
        HirType::String => "%s",
        // Opaque pointers print as hex — useful for debugging
        // class instances even before toString() lands.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_) => "%p",
        _ => return None,
    })
}

/// LLVM doesn't let us pass `i8` / `i16` / `f32` through the
/// variadic boundary — they're promoted to `i32` / `double` per
/// the C ABI. Handle the two common promotions explicitly.
fn coerce_print_arg<'ctx>(
    cg: &HirCodegen<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> BasicMetadataValueEnum<'ctx> {
    let i32_ty = cg.context.i32_type();
    let f64_ty = cg.context.f64_type();
    match v {
        BasicValueEnum::IntValue(iv) => {
            let width = iv.get_type().get_bit_width();
            if width < 32 {
                // Sign-extend small ints to i32 for printf.
                cg.builder
                    .build_int_s_extend(iv, i32_ty, "print.sext")
                    .map(BasicValueEnum::from)
                    .unwrap_or(v)
                    .into()
            } else {
                v.into()
            }
        }
        BasicValueEnum::FloatValue(fv) => {
            if fv.get_type() == cg.context.f32_type() {
                cg.builder
                    .build_float_ext(fv, f64_ty, "print.fpext")
                    .map(BasicValueEnum::from)
                    .unwrap_or(v)
                    .into()
            } else {
                v.into()
            }
        }
        _ => v.into(),
    }
}

/// Declare (idempotently) an `i32 printf(i8*, ...)` in the current
/// module and hand back its `FunctionValue`. Matches the C/POSIX
/// signature the runtime provides.
fn declare_variadic_printf<'ctx>(cg: &HirCodegen<'ctx>) -> FunctionValue<'ctx> {
    if let Some(f) = cg.module.get_function("printf") {
        return f;
    }
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let fn_ty = cg
        .context
        .i32_type()
        .fn_type(&[BasicMetadataTypeEnum::PointerType(ptr_ty)], true);
    cg.module.add_function("printf", fn_ty, None)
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
    let mangled = stdlib_symbol::mangle("std/system", short_name);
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

// Silence the unused-import lint on BasicTypeEnum; kept available
// for when string builtins grow an AxleString struct argument.
#[allow(dead_code)]
fn _keep_basic_type_enum_in_scope() -> Option<BasicTypeEnum<'static>> {
    None
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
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
            module.get_function("printf").is_some(),
            "println must declare printf",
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
            module.get_function("__axle_stdlib_system_exit").is_some(),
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
        assert!(module.get_function("__axle_stdlib_system_now").is_some());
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
