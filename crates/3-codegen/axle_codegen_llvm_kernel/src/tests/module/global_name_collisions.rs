//! Edges of symbol redirection, the get-or-define doors, and the bitcode fold
//! by need.
//!
//! The get-or-define doors key on a name, and LLVM keeps one symbol table for
//! functions and globals alike. A door that looks only in its own namespace
//! lets the second spelling of a name be renamed apart by LLVM, and the caller
//! then addresses a symbol it never created. Each assertion below accepts only
//! two honest outcomes: a refusal, or the requested name exactly.

use axle_common::IntBits;

use crate::calls::FnParams;
use crate::ir::Context;
use crate::module::redirect::{redirect_symbol, RedirectOutcome};
use crate::module::{
    get_or_create_global, get_or_declare_fn, get_or_define_tls_global, int_intrinsic_symbol,
    link_bitcodes_by_need, redirect_symbols, vector_intrinsic_symbol, GlobalScope, Module,
    ModuleLinkError,
};

/// A module declaring `alloc` as an external `ptr (i64)` function, and nothing
/// else.
fn module_declaring_alloc(ctx: &Context) -> Module<'_> {
    let module = ctx.open_module("redirect_fixture");
    let i64t = ctx.types().int(IntBits::B64);
    let ptr = ctx.types().pointer();
    module.declare_function("alloc", FnParams::new().and(i64t).fn_type(ptr), None);
    module
}

/// A refused batch reports the refusal for the whole table. A caller that sees
/// the error cannot tell a half-renamed module from a whole one, so the earlier
/// pair must not have been applied.
#[test]
fn test_redirect_symbols_refused_batch_leaves_its_earlier_pairs_unapplied() {
    let ctx = Context::new();
    let module = module_declaring_alloc(&ctx);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    let defined = module.declare_function("beta", FnParams::new().fn_type_void(ctx.types()), None);
    ir.position(ir.append_in(defined, "entry"));
    ir.ret(None).expect("ret builds");

    assert!(
        redirect_symbols(&module, &[("alloc", "counted_alloc"), ("beta", "gamma")]).is_err(),
        "a defined source in the table is refused"
    );
    assert!(
        module.function("alloc").is_some(),
        "the refused batch renamed `alloc` before it refused `beta`"
    );
}

/// A redirect onto a name held by a global must not be reported as done under
/// the requested name. LLVM would rename the function, and a call to the
/// requested name would bind to the global.
#[test]
fn test_redirect_symbol_onto_a_name_a_global_holds_does_not_report_redirected() {
    let ctx = Context::new();
    let module = module_declaring_alloc(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    module.declare_global("counted_alloc", i64t);

    let outcome =
        redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair");
    let ir = module.ir_text();

    assert!(
        outcome != RedirectOutcome::Redirected || ir.contains("declare ptr @counted_alloc("),
        "a redirect reported as done must put the symbol under the requested name:\n{ir}"
    );
}

/// The second request for a pair finds its source already renamed, which is
/// the idempotent answer the door documents.
#[test]
fn test_redirect_symbol_second_request_for_the_same_pair_finds_nothing() {
    let ctx = Context::new();
    let module = module_declaring_alloc(&ctx);

    assert_eq!(
        redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair"),
        RedirectOutcome::Redirected
    );
    assert_eq!(
        redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair"),
        RedirectOutcome::Absent,
        "the source was renamed by the first request"
    );
}

/// A table that names nothing is a well-formed request with nothing to do, and
/// its count is zero.
#[test]
fn test_redirect_symbols_empty_table_applies_nothing() {
    let ctx = Context::new();
    let module = module_declaring_alloc(&ctx);

    assert_eq!(
        redirect_symbols(&module, &[]).expect("an empty table is well formed"),
        0
    );
}

/// Pairs the module never references are skipped, and skipped pairs do not
/// count as applied.
#[test]
fn test_redirect_symbols_absent_sources_are_skipped_and_not_counted() {
    let ctx = Context::new();
    let module = ctx.open_module("nothing_to_redirect");

    assert_eq!(
        redirect_symbols(&module, &[("alloc", "counted_alloc"), ("beta", "gamma")])
            .expect("absent sources are not an error"),
        0
    );
}

/// The second pair of a repeated table finds its source already renamed by the
/// first, so the batch applies one redirect, not two.
#[test]
fn test_redirect_symbols_repeated_pair_is_counted_once() {
    let ctx = Context::new();
    let module = module_declaring_alloc(&ctx);

    assert_eq!(
        redirect_symbols(
            &module,
            &[("alloc", "counted_alloc"), ("alloc", "counted_alloc")]
        )
        .expect("the repeat finds nothing and is skipped"),
        1
    );
}

/// A function already named like the requested thread-local must not be
/// silently bypassed. The global would be created under a renamed symbol, and
/// the caller would read the function where it expects its slot.
#[test]
fn test_get_or_define_tls_global_name_taken_by_a_function_is_not_renamed() {
    let ctx = Context::new();
    let module = ctx.open_module("tls_name_taken");
    let i64t = ctx.types().int(IntBits::B64);
    module.declare_function("slot", FnParams::new().fn_type_void(ctx.types()), None);

    let result = get_or_define_tls_global(&module, "slot", i64t, GlobalScope::Module);
    let ir = module.ir_text();

    assert!(
        result.is_err() || ir.contains("@slot = "),
        "the thread-local must be refused or carry the requested name:\n{ir}"
    );
}

/// The same collision for the module-global door: a global created under a
/// renamed symbol is not the one the caller asked for.
#[test]
fn test_get_or_create_global_name_taken_by_a_function_is_not_renamed() {
    let ctx = Context::new();
    let module = ctx.open_module("global_name_taken");
    let i64t = ctx.types().int(IntBits::B64);
    module.declare_function("slot", FnParams::new().fn_type_void(ctx.types()), None);

    let result = get_or_create_global(&module, "slot", i64t, GlobalScope::Module);
    let ir = module.ir_text();

    assert!(
        result.is_err() || ir.contains("@slot = "),
        "the global must be refused or carry the requested name:\n{ir}"
    );
}

/// The intrinsic door's mirror of the collision: a name held by a global must
/// not give the caller a declaration under a different symbol.
#[test]
fn test_get_or_declare_fn_name_taken_by_a_global_is_not_renamed() {
    let ctx = Context::new();
    let module = ctx.open_module("fn_name_taken");
    let i64t = ctx.types().int(IntBits::B64);
    module.declare_global("axle_rt_fn", i64t);

    let result = get_or_declare_fn(
        &module,
        "axle_rt_fn",
        FnParams::new().fn_type_void(ctx.types()),
    );
    let ir = module.ir_text();

    assert!(
        result.is_err() || ir.contains("declare void @axle_rt_fn("),
        "the declaration must be refused or carry the requested name:\n{ir}"
    );
}

/// Only the binary import is a declaration. Every other scope holds storage
/// the caller initialises, so the door must not hand out a declaration for it.
#[test]
fn test_global_scope_defines_storage_except_for_the_binary_import() {
    assert!(GlobalScope::Module.defines_storage());
    assert!(GlobalScope::BinaryOwner.defines_storage());
    assert!(!GlobalScope::BinaryImport.defines_storage());
}

/// The overload suffix LLVM appends is the one the signature is built at. An
/// `i32` name over an `i64` signature would fail only at `verify()`.
#[test]
fn test_intrinsic_symbols_spell_the_overload_suffix_llvm_appends() {
    assert_eq!(int_intrinsic_symbol("llvm.cttz", 32), "llvm.cttz.i32");
    assert_eq!(
        vector_intrinsic_symbol("llvm.smax", 16, "i32"),
        "llvm.smax.v16i32"
    );
}

/// A symbol name holding a NUL names nothing the linker could keep. It is
/// refused before any blob is folded, because a kept symbol that silently goes
/// missing is one the destination expected to find.
#[test]
fn test_link_bitcodes_by_need_refuses_a_kept_name_holding_a_nul() {
    let ctx = Context::new();
    let module = ctx.open_module("nul_keep");

    assert!(
        matches!(
            link_bitcodes_by_need(&module, &[], &["bad\0name"]),
            Err(ModuleLinkError::Link(_))
        ),
        "a kept name with a NUL byte is a link refusal"
    );
}
