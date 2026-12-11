//! The `print` / `println` call itself: one typed `axle_printf_*` call per
//! argument, with the line ending folded into the last one.

use axle_common::abi::fn_name;
use axle_hir::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::Value;

use super::coerce::coerce_print_arg;
use super::stream::{LineEnding, PrintStream};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// What a null prints as. A format string with no directive renders its
/// literal and ignores the argument, so this doubles as the "no value here"
/// format.
const NULL_TEXT: &str = "null";

/// `print(a, b, …)` / `println(a, b, …)`: variadic by design — zero-argument
/// `print()` is a no-op and zero-argument `println()` emits only the newline.
pub(in crate::hir_codegen::builtins) fn lower_print<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
    line_ending: LineEnding,
    stream: PrintStream,
) -> Result<Value<'ctx>, CodegenError> {
    // The newline rides in the last argument's format (`println(x)` is one
    // `axle_printf_d("%d\n", x)`), saving a libc call per site.
    let last_idx = args.len().checked_sub(1);
    for (i, arg) in args.iter().enumerate() {
        let ending = if Some(i) == last_idx {
            line_ending
        } else {
            LineEnding::None
        };
        emit_print_arg(cg, arg, ending, stream)?;
    }
    if line_ending == LineEnding::Newline && args.is_empty() {
        emit_bare_newline(cg, stream)?;
    }
    // The HIR types the call `Unit`; the placeholder keeps expression slots filled.
    Ok(cg.unit_placeholder())
}

/// The standalone `axle_printf_0("\n")` of an argument-less `println()`.
fn emit_bare_newline(
    cg: &mut ProgramCodegen<'_, '_>,
    stream: PrintStream,
) -> Result<(), CodegenError> {
    let newline = intern_cstring(cg, "\n", labels::LL_CSTR)?;
    let printf_0_symbol = match stream {
        PrintStream::Stdout => fn_name::PRINTF_0,
        PrintStream::Stderr => fn_name::EPRINTF_0,
    };
    let printf_0 = cg.declare_runtime(printf_0_symbol)?;
    cg.ir().call(
        printf_0,
        &CallArgs::new().and(newline.as_c_arg()),
        labels::LL_PRINTLN_NL,
    )?;
    Ok(())
}

/// One typed `axle_printf_*` call for one argument: lower it, let
/// [`coerce_print_arg`] pick the spec and ABI shape, declare the wrapper, call.
fn emit_print_arg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arg: &HirExpr,
    ending: LineEnding,
    stream: PrintStream,
) -> Result<(), CodegenError> {
    let value = cg.lower_expr(arg)?;
    // Sema refuses an argument with no rendering (E0775) before codegen runs,
    // so a missing rendering here is a drift between the two.
    let rendering = arg
        .ty
        .print_rendering()
        .ok_or_else(|| internal_err(msg::print_unsupported_hir_type(&arg.ty)))?;
    let coerced = coerce_print_arg(cg, value, rendering, &arg.ty)?;
    let (call_val, absent) = (coerced.value, coerced.absent);
    let spec = stream.spec_for(coerced.spec)?;
    // `intern_cstring` makes one private global per distinct string, so `"%d"`
    // and `"%d\n"` cohabit.
    let fmt_of = |cg: &mut ProgramCodegen<'ctx, 'hir>, body: &str| {
        if ending == LineEnding::Newline {
            intern_cstring(cg, &format!("{body}\n"), labels::LL_CSTR)
        } else {
            intern_cstring(cg, body, labels::LL_CSTR)
        }
    };
    let fmt_ptr = fmt_of(cg, spec.fmt)?.as_c_arg();
    // A null nullable prints `null` by **selecting the format string**: a format
    // with no directive ignores its argument, so both arms are the one call.
    let fmt_ptr = match absent {
        None => fmt_ptr,
        Some(is_null) => {
            let null_fmt = fmt_of(cg, NULL_TEXT)?.as_c_arg();
            cg.ir()
                .select(is_null, null_fmt, fmt_ptr, labels::LL_PRINT_NULL_FMT)?
        }
    };
    let fn_val = cg.declare_runtime(spec.symbol)?;
    cg.ir().call(
        fn_val,
        &CallArgs::new().and(fmt_ptr).and(call_val),
        labels::LL_PRINT_CALL,
    )?;
    Ok(())
}
