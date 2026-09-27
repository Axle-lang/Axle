//! Real-call lowering for `HirCallTarget::Builtin(id)`.
//!
//! Each entry in the `axle_hir::builtins::BUILTINS` SSOT table has an
//! arity — pulled from that table — and a per-area lowering fn.
//! `lower_builtin_call` routes a call in O(1): it reads the arity by
//! index (`arity_for`) and validates the argument count against it, then
//! selects the concrete LLVM lowering from the `codegen_builtins` table
//! (one `(name, lowering)` row each) — no per-call router rebuild:
//!
//! - `__print` / `__println` / `__eprint` / `__eprintln` — the bare prelude
//!   vocabulary (`print(...)`, `println(...)`, `eprint(...)`,
//!   `eprintln(...)`; `axle_hir::builtins::BuiltinSpec::bare_prelude` is
//!   what makes a call to the stripped name resolve here with no `use` and
//!   no receiver — see `axle_sema::hir_builder::ctx::callable`). Lower to
//!   typed `axle_printf_*` / `axle_eprintf_*` wrappers (see [`print`]).
//!   Sub-i32 ints sext to i32, `f32` promotes to `f64`, pointer kinds go
//!   through `ptrtoint i64` so the variadic boundary stays well-defined.
//! - `abs` — synthesised by sema's peephole over `srem`; lowers
//!   to `@llvm.abs.iN`.
//! - Bit-counting / string-byte / hash-key intrinsics — each
//!   forwards to a per-area helper module. (SIMD lowerings live in
//!   the sibling `vector_builtins/` directory, reached via
//!   `HirCallTarget::VectorBuiltin { shape, op }`.)
//!
//! Every extern declaration is idempotent: the helpers look the
//! function up in the current module and reuse it, creating it
//! once per compilation unit.

mod bits;
mod cmp3;
mod hash;
mod print;
mod sortkey;
mod string_clone;
mod strings;
mod word;

use bits::family::{BITREVERSE, BSWAP, CTLZ, CTPOP, CTTZ, FSHL, FSHR};
use bits::lower_bit_intrinsic as bit;
pub(in crate::hir_codegen) use hash::{
    define_shared_seed as define_shared_hash_seed, emit_hash_seed_init,
};
use print::{LineEnding, PrintStream};

use axle_common::abi::fn_name;
use axle_hir::{builtins, BuiltinId, HirExpr};

use axle_codegen_kernel::dispatch::{Arity, BuiltinDispatcher};
use axle_codegen_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// A lowering fn pointer selected by [`lower_fn_for`].
type LowerFn<'ctx, 'hir> =
    fn(&mut ProgramCodegen<'ctx, 'hir>, &[HirExpr]) -> Result<Value<'ctx>, CodegenError>;

/// The back-end's [`BuiltinDispatcher`], specialised to this codegen's
/// carrier / arg / value / error types. Held as a field on
/// `ProgramCodegen`, built once per compilation by
/// [`build_builtin_dispatcher`].
pub(in crate::hir_codegen) type BuiltinRouter<'ctx, 'hir> =
    BuiltinDispatcher<ProgramCodegen<'ctx, 'hir>, HirExpr, Value<'ctx>, CodegenError>;

/// The codegen-side registry of wired builtins: one
/// `(reserved dispatch name, lowering fn)` row each. Adding a builtin = one
/// row here + its lowering fn (+ the L1 `axle_hir::builtins::BUILTINS` spec
/// sema reads for name/arity/ret). The word accesses are the one family routed
/// before it ([`lower_builtin_call`]): one lowering reads the access the
/// table's row names, rather than a row per width, order and direction. Keyed by name so a `BUILTINS` reorder resolves
/// through `id_for` rather than misrouting a raw index. The `; N` length
/// is compiler-checked: a new row that forgets to bump it reddens here.
fn codegen_builtins<'ctx, 'hir>() -> [(&'static str, LowerFn<'ctx, 'hir>); 23] {
    [
        (fn_name::PRINT, lower_print),
        (fn_name::PRINTLN, lower_println),
        (fn_name::EPRINT, lower_eprint),
        (fn_name::EPRINTLN, lower_eprintln),
        (fn_name::ABS, bits::lower_abs),
        (fn_name::HASH_KEY, hash::lower_hash_key),
        (fn_name::COMPARE, cmp3::lower_compare),
        (fn_name::SORT_KEY, sortkey::lower_sort_key),
        (fn_name::CTTZ_I32, bit::<{ CTTZ }, 32>),
        (fn_name::CTTZ_I64, bit::<{ CTTZ }, 64>),
        (fn_name::CTLZ_I32, bit::<{ CTLZ }, 32>),
        (fn_name::CTLZ_I64, bit::<{ CTLZ }, 64>),
        (fn_name::POPCNT_I32, bit::<{ CTPOP }, 32>),
        (fn_name::POPCNT_I64, bit::<{ CTPOP }, 64>),
        (fn_name::STRING_BYTE_AT, strings::lower_string_byte_at),
        (fn_name::STRING_WORD_AT, strings::lower_string_word_at),
        (fn_name::STRING_BYTE_LEN, strings::lower_string_byte_len),
        (fn_name::STRING_CLONE, string_clone::lower_string_clone),
        (fn_name::BITREVERSE_I64, bit::<{ BITREVERSE }, 64>),
        (fn_name::BSWAP_I64, bit::<{ BSWAP }, 64>),
        (fn_name::ROTL_I64, bit::<{ FSHL }, 64>),
        (fn_name::ROTR_I64, bit::<{ FSHR }, 64>),
        (fn_name::BSWAP_I32, bit::<{ BSWAP }, 32>),
    ]
}

/// Build the codegen builtin dispatcher **once** per compilation.
///
/// Resolves each [`codegen_builtins`] row's reserved name to its L1
/// `BuiltinId` and arity, bridges the arity onto the kernel enum, and
/// hands the lot to `BuiltinDispatcher::from_entries`. A row whose name
/// is absent from the L1 `BUILTINS` table is skipped (a construction
/// bug — name/spec drift — never a user error).
pub(in crate::hir_codegen) fn build_builtin_dispatcher<'ctx, 'hir>() -> BuiltinRouter<'ctx, 'hir> {
    BuiltinDispatcher::from_entries(codegen_builtins().into_iter().filter_map(|(name, lower)| {
        let id = builtins::id_for(name)?;
        let arity = builtins::arity_for(id)?;
        Some((id.0, kernel_arity(arity), lower))
    }))
}

/// `print(a, b, …)` — variadic, no trailing newline, stdout. A thin free fn
/// so the variadic `print::lower_print` (which also takes a [`LineEnding`] and
/// a [`PrintStream`]) fits the dispatcher's `fn(&mut C, &[A])` shape; its three
/// siblings below are the other three corners of the same pair of axes.
fn lower_print<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::None, PrintStream::Stdout)
}

/// `println(a, b, …)` — variadic, appends a trailing newline, stdout.
fn lower_println<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::Newline, PrintStream::Stdout)
}

/// `eprint(a, b, …)` — variadic, no trailing newline, stderr.
fn lower_eprint<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::None, PrintStream::Stderr)
}

/// `eprintln(a, b, …)` — variadic, appends a trailing newline, stderr.
fn lower_eprintln<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::Newline, PrintStream::Stderr)
}

/// Map the L1 spec-table arity onto the kernel's own `Arity`. The two
/// enums are structurally identical but live in different layers (the
/// kernel names no domain crate), so the crossing is explicit.
fn kernel_arity(a: builtins::Arity) -> Arity {
    match a {
        axle_hir::builtins::Arity::Exact(n) => Arity::Exact(n),
        axle_hir::builtins::Arity::AtLeast(n) => Arity::AtLeast(n),
        axle_hir::builtins::Arity::Variadic => Arity::Variadic,
    }
}

pub(super) fn lower_builtin_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // A word access is one lowering over the access its row names — the
    // table's width, order, direction and guard — rather than a registry row
    // per combination.
    if let Some(word) = builtins::word_intrinsic(id) {
        let arity = builtins::arity_for(id)
            .map(kernel_arity)
            .ok_or_else(|| internal_err(msg::builtin_id_out_of_range(id.0)))?;
        check_arity(id, arity, args)?;
        return word::lower_word(cg, word.access, args);
    }
    // Route through the compilation-wide `BuiltinDispatcher` built once
    // in `ProgramCodegen::new_with_opts` — no per-call rebuild.
    //
    // `lookup` COPIES the entry out (`Arity` + a plain `fn` pointer are
    // both `Copy`), so the `&cg.builtins` borrow ends at this `let`
    // before `lower(cg, args)` re-borrows `cg` mutably. Calling the
    // kernel's `dispatch(id, cg, …)` in place is impossible here: it
    // would hold `&cg.builtins` across the `&mut cg` it forwards.
    let (arity, lower) = cg
        .builtins
        .lookup(id.0)
        .ok_or_else(|| internal_err(msg::builtin_id_out_of_range(id.0)))?;
    check_arity(id, arity, args)?;
    lower(cg, args)
}

/// Sema checked the call's arity against the same table; a mismatch here is a
/// node rebuilt after that check, and is refused rather than lowered.
fn check_arity(id: BuiltinId, arity: Arity, args: &[HirExpr]) -> Result<(), CodegenError> {
    if arity.accepts(args.len()) {
        return Ok(());
    }
    Err(internal_err(msg::builtin_arity(id.0, arity, args.len())))
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir::{
        builtins, BuiltinId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, StringId, TupleShape,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::hir_codegen::compile_hir_to_module;
    use crate::hir_codegen::test_support::fn_from_stmts;

    fn sp() -> Span {
        Span::dummy()
    }

    fn call_builtin(id: u32, args: Vec<HirExpr>, ret: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ret,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Builtin(BuiltinId::new(id)),
                args,
                callee_span: sp(),
                effect: Default::default(),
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
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.function(fn_name::PRINTF_D).is_some(),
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
            HirExprKind::StringLiteral(StringId::new(0)),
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
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        // All three typed wrappers must be referenced: i32, string, f64.
        assert!(module.function(fn_name::PRINTF_D).is_some());
        assert!(module.function(fn_name::PRINTF_S).is_some());
        assert!(module.function(fn_name::PRINTF_F).is_some());
        // The trailing newline is folded into the LAST arg's fmt
        // string ("%f\n"), so the standalone axle_printf_0("\n")
        // call is gone — saves one libc call per println-with-args.
        assert!(
            module.function(fn_name::PRINTF_0).is_none(),
            "trailing newline must be folded into the last arg's fmt",
        );
        let ir = module.ir_text();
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
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.function(fn_name::PRINTF_0).is_some(),
            "bare println() must emit axle_printf_0('\\n')",
        );
        assert!(
            module.function(fn_name::PRINTF_D).is_none(),
            "no typed printers for zero args",
        );
    }

    /// `eprintln(42)` must route to the stderr `axle_eprintf_d` wrapper, not
    /// `axle_printf_d` — the whole point of the stream split
    /// (`print::stream_spec`). Without the split every `eprintln` would
    /// silently write stdout.
    #[test]
    fn eprintln_i32_emits_eprintf_not_printf() {
        let int42 = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(
                builtin_id(fn_name::EPRINTLN),
                vec![int42],
                HirType::Unit,
            )),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.function(fn_name::EPRINTF_D).is_some(),
            "eprintln(i32) must declare axle_eprintf_d",
        );
        assert!(
            module.function(fn_name::PRINTF_D).is_none(),
            "eprintln must never touch the stdout wrapper",
        );
    }

    /// Zero-arg `eprintln()` emits the stderr newline-only wrapper, mirroring
    /// `println_no_args_only_newline` on the stdout side.
    #[test]
    fn eprintln_no_args_only_eprintf_0() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(
                builtin_id(fn_name::EPRINTLN),
                vec![],
                HirType::Unit,
            )),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.function(fn_name::EPRINTF_0).is_some(),
            "bare eprintln() must emit axle_eprintf_0('\\n')",
        );
        assert!(
            module.function(fn_name::PRINTF_0).is_none(),
            "eprintln must never touch the stdout newline wrapper",
        );
    }

    /// `eprint(string)` (no newline) also routes through the stderr family —
    /// the no-newline sibling of `eprintln_i32_emits_eprintf_not_printf`.
    #[test]
    fn eprint_string_emits_eprintf_s() {
        let mut hir = HirProgram::new();
        hir.strings.push("oops".into());
        let s = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(
                builtin_id(fn_name::EPRINT),
                vec![s],
                HirType::Unit,
            )),
            sp(),
        )];
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        assert!(
            module.function(fn_name::EPRINTF_S).is_some(),
            "eprint(string) must declare axle_eprintf_s",
        );
    }

    /// `eprint(c)` on a `char` must keep the `%c` directive its stdout twin
    /// uses. `%c` and `%d` share the `axle_printf_d` wrapper, so a stderr
    /// pairing keyed on the wrapper symbol alone cannot tell them apart and
    /// renders every stderr `char` as its numeric code point — a wrong
    /// program output with nothing red to show for it.
    #[test]
    fn eprint_char_keeps_the_char_directive() {
        let c = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Char,
            HirExprKind::CharLiteral('A'),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_builtin(
                builtin_id(fn_name::EPRINT),
                vec![c],
                HirType::Unit,
            )),
            sp(),
        )];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.ir_text();
        assert!(
            ir.contains(r"%c\00"),
            "eprint(char) must intern the `%c` format string, not `%d`:\n{ir}",
        );
    }

    /// Resolve a builtin's `BuiltinId` by name so the tests survive a
    /// reorder of the `BUILTINS` table (the numeric ids are append-only
    /// but not pinned here).
    fn builtin_id(name: &str) -> u32 {
        builtins::id_for(name)
            .expect("builtin name must resolve to an id")
            .0
    }

    /// Wrap a single `print(arg)` call in `fn f() : void { … }` and
    /// compile it, returning the resulting LLVM IR text. `print` (not
    /// `println`) is used so no trailing-newline fold perturbs the
    /// declared printf wrapper under test.
    fn compile_print_arg(arg: HirExpr) -> Result<String, Vec<CodegenError>> {
        let call = call_builtin(builtin_id(fn_name::PRINT), vec![arg], HirType::Unit);
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(call), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t")?;
        module.verify().expect("emitted IR must verify");
        Ok(module.ir_text())
    }

    /// Per-print-arg-type coverage: a `Bool` arg zero-extends to i32
    /// and routes through `axle_printf_d` with a `%d` spec (so `true`
    /// prints `1`, never `-1`).
    #[test]
    fn test_coerce_print_arg_bool_emits_printf_d() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let ir = compile_print_arg(arg).expect("bool print must compile");
        // A constant `true` folds the i1→i32 zero-extension into a
        // constant, so the routing through the unsigned `%d` wrapper
        // (never the sign-extending `%ld` path) is the observable check.
        assert!(
            ir.contains(fn_name::PRINTF_D),
            "bool routes through %d wrapper"
        );
    }

    /// An `I64` arg keeps its width and routes through the `%ld`
    /// wrapper `axle_printf_ld`.
    #[test]
    fn test_coerce_print_arg_i64_emits_printf_ld() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(7),
        );
        let ir = compile_print_arg(arg).expect("i64 print must compile");
        assert!(
            ir.contains(fn_name::PRINTF_LD),
            "i64 routes through %ld wrapper"
        );
    }

    /// An `F32` arg float-extends to f64 and routes through the `%f`
    /// wrapper `axle_printf_f`.
    #[test]
    fn test_coerce_print_arg_f32_emits_printf_f_with_fpext() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F32,
            HirExprKind::FloatLiteral(1.5),
        );
        let ir = compile_print_arg(arg).expect("f32 print must compile");
        // A constant `1.5` folds the f32→f64 extension into a constant,
        // so routing through the `%f` wrapper is the observable check.
        assert!(
            ir.contains(fn_name::PRINTF_F),
            "f32 routes through %f wrapper"
        );
    }

    /// A `Char` arg keeps its i32 width and uses the `%c` spec — which
    /// reuses the `axle_printf_d` wrapper.
    #[test]
    fn test_coerce_print_arg_char_uses_percent_c_spec() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Char,
            HirExprKind::CharLiteral('Z'),
        );
        let ir = compile_print_arg(arg).expect("char print must compile");
        assert!(ir.contains("%c"), "char must use the %c format spec");
        assert!(
            ir.contains(fn_name::PRINTF_D),
            "char reuses the axle_printf_d wrapper"
        );
    }

    /// Error path: an arg whose HIR type is not a printable variant
    /// (here a `Tuple`) must surface a typed `Internal` error, never a
    /// panic or a miscompile. A mismatched `IntLiteral`/`Tuple` is caught
    /// by the literal-lowering guard before `coerce_print_arg`'s
    /// exhaustive arm; either way the failure is a typed `Internal`
    /// error, which is the contract this test pins (no panic family,
    /// CONV-023).
    #[test]
    fn test_coerce_print_arg_unsupported_type_errors() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Tuple(TupleShape::default()),
            HirExprKind::IntLiteral(0),
        );
        let errs = compile_print_arg(arg).expect_err("printing a tuple must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed Internal CodegenError (no panic) — got {:?}",
            errs,
        );
    }

    /// Compile `fn f() : ret { return <builtin call>; }` and return its
    /// IR text, or the codegen errors. Used by the arity / type-reject
    /// regressions below — the builtin result must be `return`ed so the
    /// function body type-checks at the LLVM level.
    fn compile_builtin_returning(
        name: &str,
        args: Vec<HirExpr>,
        ret: HirType,
    ) -> Result<String, Vec<CodegenError>> {
        let call = call_builtin(builtin_id(name), args, ret.clone());
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", ret, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t")?;
        module.verify().expect("emitted IR must verify");
        Ok(module.ir_text())
    }

    fn int_lit(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(v))
    }

    #[test]
    fn test_lower_abs_i32_emits_llvm_abs() {
        let ir =
            compile_builtin_returning(fn_name::ABS, vec![int_lit(HirType::I32, -3)], HirType::I32)
                .expect("abs(i32) must compile");
        assert!(
            ir.contains("llvm.abs.i32"),
            "abs must lower to the @llvm.abs.i32 intrinsic — IR:\n{ir}"
        );
    }

    #[test]
    fn test_lower_abs_wrong_arity_errors() {
        let errs = compile_builtin_returning(fn_name::ABS, vec![], HirType::I32)
            .expect_err("abs() with zero args must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "abs arity mismatch must be a typed Internal error (no panic) — got {errs:?}"
        );
    }

    #[test]
    fn test_hash_key_i64_inlines_mix_and_returns_i64() {
        let ir = compile_builtin_returning(
            fn_name::HASH_KEY,
            vec![int_lit(HirType::I64, 42)],
            HirType::I64,
        )
        .expect("hash_key(i64) must compile");
        // The inline double-keyed SplitMix64 multiplies by the named
        // avalanche constant — its presence proves the inline path ran
        // rather than an FFI hop.
        assert!(
            ir.contains("mul") && ir.contains("xor"),
            "hash_key(i64) must inline the SplitMix64 mix — IR:\n{ir}"
        );
    }

    #[test]
    fn test_hash_key_wrong_arity_errors() {
        let errs = compile_builtin_returning(fn_name::HASH_KEY, vec![], HirType::I64)
            .expect_err("hash_key() with zero args must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "hash_key arity mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_hash_key_f64_rejected() {
        let f = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(1.0),
        );
        let errs = compile_builtin_returning(fn_name::HASH_KEY, vec![f], HirType::I64)
            .expect_err("hash_key(f64) must be rejected — NaN-equality footgun");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "hash_key(f64) must surface a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_compare_i32_folds_to_signed_three_way() {
        // Constant operands let LLVM fold the whole `zext(gt) - zext(lt)`
        // chain at IR-build time, so the emitted `ret i32 <k>` IS the
        // three-way result — a stronger check than matching instruction
        // text: `compare(3, 7)` must fold to exactly `-1`.
        let ir = compile_builtin_returning(
            fn_name::COMPARE,
            vec![int_lit(HirType::I32, 3), int_lit(HirType::I32, 7)],
            HirType::I32,
        )
        .expect("compare(i32, i32) must compile");
        assert!(
            ir.contains("ret i32 -1"),
            "compare(3, 7) must fold to -1 — IR:\n{ir}"
        );
    }

    #[test]
    fn test_compare_f64_nan_sorts_last() {
        // A NaN literal exercises the NaN-last total order at fold time:
        // `compare(NaN, 2.5)` must be +1 (NaN after every non-NaN). A
        // plain ordered compare would fold to 0 (both OGT/OLT false), so
        // folding to 1 uniquely proves the NaN handling is wired.
        let f = |v: f64| {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::F64,
                HirExprKind::FloatLiteral(v),
            )
        };
        let ir =
            compile_builtin_returning(fn_name::COMPARE, vec![f(f64::NAN), f(2.5)], HirType::I32)
                .expect("compare(f64, f64) must compile");
        assert!(
            ir.contains("ret i32 1"),
            "compare(NaN, 2.5) must fold to +1 (NaN sorts last) — IR:\n{ir}"
        );
    }

    #[test]
    fn test_compare_wrong_arity_errors() {
        let errs = compile_builtin_returning(
            fn_name::COMPARE,
            vec![int_lit(HirType::I32, 1)],
            HirType::I32,
        )
        .expect_err("compare() with one arg must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "compare arity mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_compare_unsupported_type_errors() {
        // A tuple has no total order; compare must surface a typed
        // Internal error (no panic, CONV-023) rather than miscompile.
        let t = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Tuple(TupleShape::default()),
            HirExprKind::IntLiteral(0),
        );
        let errs = compile_builtin_returning(fn_name::COMPARE, vec![t.clone(), t], HirType::I32)
            .expect_err("compare on a non-orderable type must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "compare(tuple) must surface a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_cttz_i32_emits_intrinsic() {
        let ir = compile_builtin_returning(
            fn_name::CTTZ_I32,
            vec![int_lit(HirType::I32, 16)],
            HirType::I32,
        )
        .expect("cttz_i32 must compile");
        assert!(
            ir.contains("llvm.cttz.i32"),
            "cttz_i32 must lower to @llvm.cttz.i32 — IR:\n{ir}"
        );
    }

    #[test]
    fn test_bit_intrinsic_wrong_arity_errors() {
        let errs = compile_builtin_returning(fn_name::CTTZ_I32, vec![], HirType::I32)
            .expect_err("cttz_i32() with zero args must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "bit-intrinsic arity mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_bit_intrinsic_width_mismatch_errors() {
        // `cttz_i32` declared with an i64 operand: the width guard must
        // reject rather than silently widen (which would inflate a
        // leading/trailing-zero count).
        let errs = compile_builtin_returning(
            fn_name::CTTZ_I32,
            vec![int_lit(HirType::I64, 16)],
            HirType::I32,
        )
        .expect_err("cttz_i32 on an i64 operand must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "bit-intrinsic width mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_string_byte_at_wrong_arity_errors() {
        let s = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        );
        let mut hir = HirProgram::new();
        hir.strings.push("ab".into());
        let call = call_builtin(builtin_id(fn_name::STRING_BYTE_AT), vec![s], HirType::I32);
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("string_byte_at with one arg must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "string_byte_at arity mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn unknown_builtin_id_errors() {
        let call = call_builtin(99, vec![], HirType::Unit);
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(call), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(fn_from_stmts("f", HirType::Unit, stmts));
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "t").unwrap_err();
        // Assert against the structured `Internal` variant +
        // its message text, not a `format!("{:?}", e)` Debug round-trip.
        // The original test would silently keep passing if the
        // CodegenError variant rename, since `{:?}` re-emits whatever
        // shape Debug gave it.
        assert!(
            errs.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if message.contains("BuiltinId(99)")
            )),
            "expected an Internal CodegenError mentioning BuiltinId(99) — got {:?}",
            errs,
        );
    }

    /// Lock the hand-written `axle_hir::builtins::Arity` → kernel
    /// `axle_codegen_kernel::dispatch::Arity` bridge (`kernel_arity`). The two enums
    /// are structurally identical but live in different layers; the
    /// `match` in `kernel_arity` is already exhaustive at compile time (a
    /// new source variant reddens it), and this pins the value mapping so
    /// an `Exact`↔`AtLeast` transposition can't slip through silently.
    #[test]
    fn kernel_arity_bridges_every_variant_in_phase() {
        use axle_hir::builtins::Arity as H;

        use axle_codegen_kernel::dispatch::Arity as K;

        assert_eq!(super::kernel_arity(H::Exact(3)), K::Exact(3));
        assert_eq!(super::kernel_arity(H::AtLeast(2)), K::AtLeast(2));
        assert_eq!(super::kernel_arity(H::Variadic), K::Variadic);
    }

    // ── `builtins::bits` — IR-shape coverage ─────────────────────────────
    //
    // Each bit intrinsic must emit the exact LLVM intrinsic call the
    // module doc promises (`@llvm.cttz.iN` / `@llvm.ctlz.iN` /
    // `@llvm.ctpop.iN` / `@llvm.bitreverse.iN` / `@llvm.bswap.iN` /
    // `@llvm.fshl.iN` / `@llvm.fshr.iN`). Two intrinsics with adjacent
    // names (`cttz`/`ctlz`, `fshl`/`fshr`) are exactly the kind of typo a
    // copy-paste introduces, so the call-site text is asserted precisely
    // rather than merely checking the lowering didn't error.

    #[test]
    fn test_lower_ctlz_i32_emits_exact_intrinsic_call() {
        let ir = compile_builtin_returning(
            fn_name::CTLZ_I32,
            vec![int_lit(HirType::I32, 16)],
            HirType::I32,
        )
        .expect("ctlz_i32 must compile");
        assert!(
            ir.contains("call i32 @llvm.ctlz.i32(i32 16, i1 false)"),
            "ctlz_i32(16) must call @llvm.ctlz.i32(i32 16, i1 false) — IR:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.cttz"),
            "ctlz_i32 must not call the trailing-zero intrinsic — IR:\n{ir}"
        );
    }

    #[test]
    fn test_lower_ctlz_i64_emits_i64_intrinsic() {
        let ir = compile_builtin_returning(
            fn_name::CTLZ_I64,
            vec![int_lit(HirType::I64, 4)],
            HirType::I64,
        )
        .expect("ctlz_i64 must compile");
        assert!(
            ir.contains("call i64 @llvm.ctlz.i64(i64 4, i1 false)"),
            "ctlz_i64(4) must call @llvm.ctlz.i64(i64 4, i1 false) — IR:\n{ir}"
        );
    }

    #[test]
    fn test_lower_popcnt_i32_emits_single_arg_call() {
        let ir = compile_builtin_returning(
            fn_name::POPCNT_I32,
            vec![int_lit(HirType::I32, 7)],
            HirType::I32,
        )
        .expect("popcnt_i32 must compile");
        // `ctpop` takes no `is_zero_poison` flag — a single-argument call,
        // unlike `cttz`/`ctlz`. Asserting the exact call text catches a
        // regression that accidentally threads the poison bool through.
        assert!(
            ir.contains("call i32 @llvm.ctpop.i32(i32 7)"),
            "popcnt_i32(7) must call @llvm.ctpop.i32(i32 7) with no extra arg — IR:\n{ir}"
        );
    }

    #[test]
    fn test_lower_popcnt_i64_emits_i64_intrinsic() {
        let ir = compile_builtin_returning(
            fn_name::POPCNT_I64,
            vec![int_lit(HirType::I64, 255)],
            HirType::I64,
        )
        .expect("popcnt_i64 must compile");
        assert!(
            ir.contains("call i64 @llvm.ctpop.i64(i64 255)"),
            "popcnt_i64(255) must call @llvm.ctpop.i64(i64 255) — IR:\n{ir}"
        );
    }

    #[test]
    fn test_lower_bitreverse_i64_emits_exact_intrinsic_call() {
        let ir = compile_builtin_returning(
            fn_name::BITREVERSE_I64,
            vec![int_lit(HirType::I64, 1)],
            HirType::I64,
        )
        .expect("bitreverse_i64 must compile");
        assert!(
            ir.contains("call i64 @llvm.bitreverse.i64(i64 1)"),
            "bitreverse_i64(1) must call @llvm.bitreverse.i64(i64 1) — IR:\n{ir}"
        );
    }

    #[test]
    fn test_lower_bswap_i64_emits_exact_intrinsic_call() {
        let ir = compile_builtin_returning(
            fn_name::BSWAP_I64,
            vec![int_lit(HirType::I64, 1)],
            HirType::I64,
        )
        .expect("bswap_i64 must compile");
        assert!(
            ir.contains("call i64 @llvm.bswap.i64(i64 1)"),
            "bswap_i64(1) must call @llvm.bswap.i64(i64 1) — IR:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.bitreverse"),
            "bswap_i64 must not call the bit-reverse intrinsic — IR:\n{ir}"
        );
    }

    /// Compile `fn g(n : i32) : i64 { return <builtin>(1, n); }` — a
    /// non-constant `i32` rotate-count parameter so the width-reconciling
    /// `zext` survives IR-build-time constant folding (a literal count
    /// would fold the zext into a bare constant, hiding the widening
    /// instruction the rotate lowering is supposed to emit).
    fn compile_rotate_with_param_count(name: &str) -> String {
        use axle_hir::{HirParameter, ParamId};

        let n_param = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let call = call_builtin(
            builtin_id(name),
            vec![int_lit(HirType::I64, 1), n_param],
            HirType::I64,
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(HirFunction {
            name: "g".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: HirType::I32,
                ..Default::default()
            }],
            return_type: HirType::I64,
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        });
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("rotate must compile");
        module.verify().expect("emitted IR must verify");
        module.ir_text()
    }

    /// `rotl_i64(x, n)` lowers to `@llvm.fshl.i64(x, x, n)` — the
    /// rotate-count operand (`i32` per the stdlib wrapper) is
    /// zero-extended to `i64` before the call since the funnel-shift
    /// intrinsic is monomorphic on the value width.
    #[test]
    fn test_lower_rotl_i64_zext_counts_then_calls_fshl() {
        let ir = compile_rotate_with_param_count(fn_name::ROTL_I64);
        assert!(
            ir.contains("zext i32 %load.param.0 to i64"),
            "rotl_i64's i32 rotate count must zext to i64 — IR:\n{ir}"
        );
        assert!(
            ir.contains("call i64 @llvm.fshl.i64(i64 1, i64 1, i64"),
            "rotl_i64(1, n) must call @llvm.fshl.i64(1, 1, <zext count>) — IR:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.fshr"),
            "rotl_i64 must not call the funnel-shift-right intrinsic — IR:\n{ir}"
        );
    }

    /// `rotr_i64(x, n)` lowers to `@llvm.fshr.i64(x, x, n)` — the mirror
    /// of [`test_lower_rotl_i64_zext_counts_then_calls_fshl`], asserting
    /// the right-rotate intrinsic specifically (an `fshl`/`fshr` swap is
    /// silent: both compile and both produce a rotate, just the wrong
    /// direction).
    #[test]
    fn test_lower_rotr_i64_calls_fshr_not_fshl() {
        let ir = compile_rotate_with_param_count(fn_name::ROTR_I64);
        assert!(
            ir.contains("call i64 @llvm.fshr.i64(i64 1, i64 1, i64"),
            "rotr_i64(1, n) must call @llvm.fshr.i64(1, 1, <zext count>) — IR:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.fshl"),
            "rotr_i64 must not call the funnel-shift-left intrinsic — IR:\n{ir}"
        );
    }

    #[test]
    fn test_rotl_wrong_arity_errors() {
        let errs = compile_builtin_returning(
            fn_name::ROTL_I64,
            vec![int_lit(HirType::I64, 1)],
            HirType::I64,
        )
        .expect_err("rotl_i64 with one arg must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "rotl_i64 arity mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    /// `rotl_i64` declared with an `i32` value operand (should be `i64`):
    /// the width guard must reject rather than silently zero-extend, which
    /// would rotate within the wrong bit width.
    #[test]
    fn test_rotl_value_width_mismatch_errors() {
        let errs = compile_builtin_returning(
            fn_name::ROTL_I64,
            vec![int_lit(HirType::I32, 1), int_lit(HirType::I32, 4)],
            HirType::I64,
        )
        .expect_err("rotl_i64 with an i32 value operand must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "rotl_i64 value-width mismatch must be a typed Internal error — got {errs:?}"
        );
    }

    #[test]
    fn test_popcnt_width_mismatch_errors() {
        let errs = compile_builtin_returning(
            fn_name::POPCNT_I32,
            vec![int_lit(HirType::I64, 7)],
            HirType::I32,
        )
        .expect_err("popcnt_i32 on an i64 operand must error");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "popcnt_i32 width mismatch must be a typed Internal error — got {errs:?}"
        );
    }
}
