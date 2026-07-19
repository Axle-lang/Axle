//! [`define_tls_global`] — the linkage / storage-class stamp.
//!
//! Both stamps are load-bearing and neither shows up as invalid IR when
//! wrong: drop `internal` and the symbol starts colliding with a
//! like-named global in another translation unit; drop `thread_local` and
//! every thread shares one slot, which is a data race, not a build error.
//! The initializer caveat is the third trap — inkwell leaves an
//! uninitialised global as a *declaration*, so a caller that forgets one
//! ships an undefined symbol, and that one *is* verifier-visible.

use crate::define_tls_global;
use inkwell::context::Context;
use inkwell::module::Linkage;

#[test]
fn test_define_tls_global_stamps_internal_linkage_and_thread_local() {
    let ctx = Context::create();
    let module = ctx.create_module("t");

    let g = define_tls_global(&module, "slot", ctx.i64_type().into());

    assert_eq!(
        g.get_linkage(),
        Linkage::Internal,
        "external linkage would let this global collide across translation units"
    );
    assert!(
        g.is_thread_local(),
        "without thread_local every thread shares one slot — a data race, not a build error"
    );
    assert_eq!(g.get_name().to_str().unwrap(), "slot");
    assert!(
        module.get_global("slot").is_some(),
        "the global must be reachable by name from the module"
    );
}

#[test]
fn test_define_tls_global_leaves_the_initializer_to_the_caller() {
    let ctx = Context::create();
    let module = ctx.create_module("t");

    let g = define_tls_global(&module, "slot", ctx.i64_type().into());

    // The doc's caveat, pinned: no initializer means this is still only a
    // declaration. A caller that stops here ships an undefined symbol.
    assert!(g.get_initializer().is_none());
}

#[test]
fn test_define_tls_global_with_an_initializer_is_a_valid_definition() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let i64t = ctx.i64_type();

    let g = define_tls_global(&module, "slot", i64t.into());
    g.set_initializer(&i64t.const_zero());

    assert!(g.get_initializer().is_some());
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("internal thread_local"),
        "both stamps must reach the emitted IR — IR was:\n{ir}"
    );
    // An internal global with no initializer is an invalid declaration; only
    // the initialised form is a definition LLVM accepts.
    assert_valid!(module);
}

#[test]
fn test_define_tls_global_honours_the_requested_type() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let i64t = ctx.i64_type();
    let ty = ctx.struct_type(&[i64t.into(), i64t.into()], false);

    let g = define_tls_global(&module, "pair", ty.into());
    g.set_initializer(&ty.const_zero());

    assert_eq!(
        g.get_value_type().into_struct_type(),
        ty,
        "the caller's type must be the global's value type, not a pointer to it"
    );
    assert_valid!(module);
}
