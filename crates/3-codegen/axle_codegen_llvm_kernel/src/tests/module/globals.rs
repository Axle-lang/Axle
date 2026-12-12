//! [`get_or_define_tls_global`] — the linkage / storage-class stamp and its
//! get-or-define contract.
//!
//! Both stamps are load-bearing and neither shows up as invalid IR when
//! wrong: drop `internal` and the symbol starts colliding with a
//! like-named global in another translation unit; drop `thread_local` and
//! every thread shares one slot, which is a data race, not a build error.
//! The initializer caveat is the third trap — inkwell leaves an
//! uninitialised global as a *declaration*, so a caller that forgets one
//! ships an undefined symbol, and that one *is* verifier-visible.
//!
//! The fourth is idempotence: a second definition of the same name is not
//! rejected by LLVM, it is *renamed* (`slot.1`), leaving two thread-local
//! slots where the caller means one.

use axle_common::IntBits;

use crate::annotate::ProvenAlignment;
use crate::calls::FnParams;
use crate::ir::{Context, IrError, Value};
use crate::module::{get_or_define_tls_global, GlobalScope, Linkage, TlsModel};
use crate::types::{Packing, Repr};
use crate::widths::SignFill;

#[test]
fn test_get_or_define_tls_global_stamps_internal_linkage_and_thread_local() {
    let ctx = Context::new();
    let module = ctx.open_module("t");

    let g = get_or_define_tls_global(
        &module,
        "slot",
        ctx.types().int(IntBits::B64),
        GlobalScope::Module,
    )
    .expect("first define");

    assert_eq!(
        g.linkage(),
        Linkage::Internal,
        "external linkage would let this global collide across translation units"
    );
    assert!(
        g.is_thread_local(),
        "without thread_local every thread shares one slot — a data race, not a build error"
    );
    assert_eq!(g.name(), "slot");
    assert!(
        module.global("slot").is_some(),
        "the global must be reachable by name from the module"
    );
}

#[test]
fn test_get_or_define_tls_global_leaves_the_initializer_to_the_caller() {
    let ctx = Context::new();
    let module = ctx.open_module("t");

    let g = get_or_define_tls_global(
        &module,
        "slot",
        ctx.types().int(IntBits::B64),
        GlobalScope::Module,
    )
    .expect("first define");

    // The doc's caveat, pinned: no initializer means this is still only a
    // declaration. A caller that stops here ships an undefined symbol.
    assert!(g.initializer().is_none());
}

#[test]
fn test_get_or_define_tls_global_with_an_initializer_is_a_valid_definition() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let i64t = ctx.types().int(IntBits::B64);

    let g =
        get_or_define_tls_global(&module, "slot", i64t, GlobalScope::Module).expect("first define");
    g.set_initializer(i64t.const_zero());

    assert!(g.initializer().is_some());
    let ir = module.ir_text();
    assert!(
        ir.contains("internal thread_local"),
        "both stamps must reach the emitted IR — IR was:\n{ir}"
    );
    // An internal global with no initializer is an invalid declaration; only
    // the initialised form is a definition LLVM accepts.
    assert_valid!(module);
}

#[test]
fn test_get_or_define_tls_global_honours_the_requested_type() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let i64t = ctx.types().int(IntBits::B64);
    let ty = ctx
        .types()
        .struct_of(&[i64t.into(), i64t.into()], Packing::Padded);

    let g =
        get_or_define_tls_global(&module, "pair", ty, GlobalScope::Module).expect("first define");
    g.set_initializer(ty.const_zero());

    assert_eq!(
        g.value_type()
            .and_then(Repr::as_struct)
            .expect("the global holds a struct"),
        ty,
        "the caller's type must be the global's value type, not a pointer to it"
    );
    assert_valid!(module);
}

/// The second call must hand back the *first* global, and the module must
/// still carry exactly one. A plain `add_global` passes every other test in
/// this file while leaving `slot` and `slot.1` behind — the reader and the
/// writer then address different thread-local slots, in valid IR.
#[test]
fn test_get_or_define_tls_global_second_call_returns_the_first_global() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let i64t = ctx.types().int(IntBits::B64);

    let first =
        get_or_define_tls_global(&module, "slot", i64t, GlobalScope::Module).expect("first define");
    let second = get_or_define_tls_global(&module, "slot", i64t, GlobalScope::Module)
        .expect("second define is a get");
    first.set_initializer(i64t.const_zero());

    assert_eq!(
        first, second,
        "the same name must return the identical GlobalValue, not a renamed twin"
    );
    assert_eq!(
        module.globals().count(),
        1,
        "a second define must not add a second global; IR was:\n{}",
        module.ir_text()
    );
    assert!(
        second.is_thread_local(),
        "the returned global keeps the first creator's storage class"
    );
    assert_valid!(module);
}

/// Two sites disagreeing on the slot's type is a drift: handing back the
/// existing global would make the second site load at a type the storage was
/// never laid out for.
#[test]
fn test_get_or_define_tls_global_conflicting_type_is_a_drift_error() {
    let ctx = Context::new();
    let module = ctx.open_module("t");

    get_or_define_tls_global(
        &module,
        "slot",
        ctx.types().int(IntBits::B64),
        GlobalScope::Module,
    )
    .expect("first define");
    let err = get_or_define_tls_global(
        &module,
        "slot",
        ctx.types().int(IntBits::B32),
        GlobalScope::Module,
    )
    .expect_err("a conflicting value type must not be accepted");

    assert!(
        matches!(err, IrError::Shape { .. }),
        "type drift must surface as IrError::Shape; got {err:?}"
    );
}

/// A pre-existing non-thread-local global of the right type is the subtler
/// drift: the types agree, so a type-only check would hand back a slot every
/// thread shares — the data race the `thread_local` stamp exists to prevent.
#[test]
fn test_get_or_define_tls_global_non_tls_existing_global_is_a_drift_error() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let i64t = ctx.types().int(IntBits::B64);
    let plain = module.declare_global("slot", i64t);
    plain.set_initializer(i64t.const_zero());

    let err = get_or_define_tls_global(&module, "slot", i64t, GlobalScope::Module)
        .expect_err("a non-thread-local global must not be adopted as a TLS slot");

    assert!(
        matches!(err, IrError::Shape { .. }),
        "storage-class drift must surface as IrError::Shape; got {err:?}"
    );
}

/// The owning module of a split binary defines the global `external`, so every
/// other module's declaration resolves against it. `internal` here would give
/// each module its own slot — one cursor written, another read, valid IR and no
/// diagnostic.
#[test]
fn test_get_or_define_tls_global_binary_owner_is_external_and_local_exec() {
    let ctx = Context::new();
    let module = ctx.open_module("t");

    let g = get_or_define_tls_global(
        &module,
        "slot",
        ctx.types().int(IntBits::B64),
        GlobalScope::BinaryOwner,
    )
    .expect("first define");

    assert_eq!(
        g.linkage(),
        Linkage::External,
        "the owning module must export the symbol the importers resolve against"
    );
    assert!(g.is_thread_local());
    assert_eq!(
        g.tls_model(),
        Some(TlsModel::LocalExec),
        "an external thread-local otherwise gets a __tls_get_addr call per access"
    );
    assert!(
        GlobalScope::BinaryOwner.defines_storage(),
        "the owner installs the initializer"
    );
}

/// An importing module leaves the global a declaration: `external`, and its
/// scope reports that it carries no storage, so the caller installs no
/// initializer. One with an initializer would be a second definition.
#[test]
fn test_get_or_define_tls_global_binary_import_is_a_declaration() {
    let ctx = Context::new();
    let module = ctx.open_module("t");

    let g = get_or_define_tls_global(
        &module,
        "slot",
        ctx.types().int(IntBits::B64),
        GlobalScope::BinaryImport,
    )
    .expect("first define");

    assert_eq!(g.linkage(), Linkage::External);
    assert!(
        g.initializer().is_none(),
        "an importing module must leave the symbol undefined"
    );
    assert!(
        !GlobalScope::BinaryImport.defines_storage(),
        "an importer that installed an initializer would define the symbol twice"
    );
}

/// The default is the single-module answer, so every existing caller keeps the
/// `internal` linkage it had.
#[test]
fn test_global_scope_default_is_module_private() {
    assert_eq!(GlobalScope::default(), GlobalScope::Module);
    assert!(GlobalScope::Module.defines_storage());
}

/// A global's alignment is stated as a proof, so the door cannot be handed a
/// value LLVM has no `align` encoding for; what it is handed reaches the
/// printed global. An `i8` global is used so the stated alignment differs from
/// the one the type would imply — an `i64` would print `align 8` either way,
/// and the assertion would hold with the door ignored.
#[test]
fn test_global_set_alignment_states_the_proven_alignment() {
    let ctx = Context::new();
    let module = ctx.open_module("aligned");
    let i8t = ctx.types().int(IntBits::B8);
    let g = module.declare_global("hdr", i8t);
    g.set_initializer(i8t.const_zero());
    g.set_alignment(ProvenAlignment::claim(8).expect("8 is a claimable alignment"));

    let ir = module.ir_text();
    let hdr_line = ir
        .lines()
        .find(|line| line.starts_with("@hdr ="))
        .expect("the global must be printed");
    assert!(
        hdr_line.contains("align 8"),
        "the proven alignment must reach the global: {hdr_line}\n{ir}"
    );
    assert_valid!(module);
}

/// A C string is content-addressed by construction, so no caller has to
/// remember — the omission this closes was one of the two sites forgetting.
#[test]
fn test_an_interned_c_string_is_content_addressed() {
    let ctx = Context::new();
    let module = ctx.open_module("cstr");
    let builder = ctx.open_builder();
    let f = module.declare_function("f", FnParams::new().fn_type_void(ctx.types()), None);
    let fb = builder.ir();
    fb.position(fb.append_in(f, "entry"));

    fb.global_string_ptr("hello", "msg").expect("a global");

    let ir = module.ir_text();
    for expected in ["private", "unnamed_addr", "constant"] {
        assert!(
            ir.contains(expected),
            "the string must print `{expected}`:\n{ir}"
        );
    }
}

/// The three attributes land together.
///
/// Asserted on the printed global rather than on the calls: a subset is the
/// failure this door exists to prevent, and a subset is silent — the linker
/// simply folds nothing, or folds something it should not have.
#[test]
fn test_a_content_addressed_global_carries_all_three_attributes() {
    let ctx = Context::new();
    let module = ctx.open_module("content");
    let byte = ctx.types().int(IntBits::B8);
    let text: Vec<Value> = b"hello"
        .iter()
        .map(|b| byte.const_bits(u64::from(*b), SignFill::Zeroed).into())
        .collect();
    let bytes = ctx
        .types()
        .const_array(byte.into(), &text)
        .expect("constant bytes form a constant array");

    crate::module::define_content_addressed(&module, "text", bytes.into());

    let ir = module.ir_text();
    for expected in ["private", "unnamed_addr", "constant"] {
        assert!(
            ir.contains(expected),
            "the global must print `{expected}`:\n{ir}"
        );
    }
}
