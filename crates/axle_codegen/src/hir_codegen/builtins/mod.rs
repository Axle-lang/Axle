//! Real-call lowering for `HirCallTarget::Builtin(id)`.
//!
//! The five builtins registered by
//! `axle_sema::hir_builder::builtins::BUILTIN_NAMES` get routed to
//! concrete LLVM calls:
//!
//! - `print` / `println` → typed `axle_printf_*` wrappers from
//!   `axle_runtime.lib` (see [`print`]). Sub-i32 ints sext to i32,
//!   `f32` promotes to `f64`, pointer kinds go through `ptrtoint i64`
//!   so the variadic boundary stays well-defined.
//! - `exit` / `sleep` / `now` → `__axle_stdlib_system_*` FFI
//!   externs (see [`system`]).
//!
//! Every extern declaration is idempotent: the helpers look the
//! function up in the current module and reuse it, creating it
//! once per compilation unit.

mod print;
mod system;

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
    Exit,
    Sleep,
    Now,
}

fn classify(id: BuiltinId) -> Option<Builtin> {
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
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let Some(which) = classify(id) else {
        return Err(internal_err(msg::builtin_id_out_of_range(id.0)));
    };
    match which {
        Builtin::Print => print::emit_print(cg, args, false),
        Builtin::Println => print::emit_print(cg, args, true),
        Builtin::Exit => system::emit_stdlib_system_call(cg, fn_name::EXIT, args),
        Builtin::Sleep => system::emit_stdlib_system_call(cg, fn_name::SLEEP, args),
        Builtin::Now => system::emit_stdlib_system_call(cg, fn_name::NOW, args),
    }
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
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
