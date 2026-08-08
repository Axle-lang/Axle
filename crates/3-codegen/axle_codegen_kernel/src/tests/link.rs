//! Module folding — the three entry points of [`crate::link`].
//!
//! Every buffer these take is handed to an inkwell `MemoryBuffer`
//! constructor that **asserts** a trailing NUL byte (and indexes
//! `len - 1`, so an empty slice is an out-of-bounds panic). A blob that
//! took a trip through the filesystem, or a `build.rs` that forgot the
//! terminator, would therefore abort the compiler from a crate whose whole
//! contract is typed errors. The refusal tests below would *panic* rather
//! than fail without the guard — which is the point: they cannot pass on a
//! version that lets the assert through.
//!
//! The accept side matters just as much: the guard must not reject what the
//! real caller passes, so the bitcode path is exercised with inkwell's own
//! `write_bitcode_to_memory` output — the exact producer the back-end feeds
//! it — rather than a hand-typed byte string.

use crate::link::{
    import_ir_as_available_externally, import_ir_as_linkonce_odr, link_bitcode_module,
    ModuleLinkError, LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES,
};
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};

/// A textual leaf: one definition carrying host-CPU tuning (which the import
/// paths strip) and one declaration (which they must leave alone). Trailing
/// NUL included, as every real producer must.
const LEAF_IR: &[u8] = b"define i64 @leaf(i64 %x) #0 {\n\
entry:\n\
  call void @host_only()\n\
  %r = add i64 %x, 1\n\
  ret i64 %r\n\
}\n\
declare void @host_only()\n\
attributes #0 = { \"target-cpu\"=\"skylake\" \"target-features\"=\"+avx2\" }\n\0";

/// The destination shape the back-end actually links into: a module that
/// already **references** the leaf.
///
/// Both import linkages mean "discard me if nothing needs me" — that is the
/// point of `available_externally` (the real body is in the staticlib) and of
/// `linkonce_odr` (mergeable, `globaldce`-able). LLVM honours that during the
/// link itself, so folding into an empty module leaves an empty module. A test
/// that asserted on that setup would be asserting on a case the caller never
/// produces.
fn dest_calling_leaf(ctx: &Context) -> Module<'_> {
    let dest = ctx.create_module("dest");
    let i64t = ctx.i64_type();
    let leaf = dest.add_function("leaf", i64t.fn_type(&[i64t.into()], false), None);
    let caller = dest.add_function("caller", i64t.fn_type(&[], false), None);
    let builder = ctx.create_builder();
    builder.position_at_end(ctx.append_basic_block(caller, "entry"));
    let call = builder
        .build_call(leaf, &[i64t.const_int(1, false).into()], "c")
        .expect("a direct call to a declared function builds");
    let v = crate::builder::call_site_basic(call)
        .expect("leaf returns i64, so the call yields a basic value");
    builder.build_return(Some(&v)).expect("ret builds");
    dest
}

/// `LEAF_IR` with its terminator chopped off — the shape a blob read back
/// from a file, or built by a producer that forgot the NUL, actually has.
fn leaf_ir_unterminated() -> &'static [u8] {
    &LEAF_IR[..LEAF_IR.len() - 1]
}

#[test]
fn test_import_ir_as_available_externally_retags_definitions_and_strips_tuning() {
    let ctx = Context::create();
    let dest = dest_calling_leaf(&ctx);

    import_ir_as_available_externally(&dest, &ctx, LEAF_IR, "leaf")
        .expect("a NUL-terminated, well-formed leaf must fold");

    let leaf = dest
        .get_function("leaf")
        .expect("the definition is folded in");
    assert_eq!(
        leaf.get_linkage(),
        Linkage::AvailableExternally,
        "the real body lives in the staticlib; this copy exists to be inlined"
    );
    let decl = dest
        .get_function("host_only")
        .expect("the declaration is folded in");
    assert_eq!(
        decl.get_linkage(),
        Linkage::External,
        "a declaration must stay external or the linker stops resolving it"
    );
    for key in [LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES] {
        assert!(
            leaf.get_string_attribute(AttributeLoc::Function, key)
                .is_none(),
            "{key} must be stripped or the inliner refuses on a feature-subset \
             check; IR was:\n{}",
            dest.print_to_string().to_string()
        );
    }
}

#[test]
fn test_import_ir_as_linkonce_odr_retags_definitions() {
    let ctx = Context::create();
    let dest = dest_calling_leaf(&ctx);

    import_ir_as_linkonce_odr(&dest, &ctx, LEAF_IR, "leaf")
        .expect("a NUL-terminated, well-formed leaf must fold");

    let leaf = dest
        .get_function("leaf")
        .expect("the definition is folded in");
    assert_eq!(
        leaf.get_linkage(),
        Linkage::LinkOnceODR,
        "this leaf must be emitted as a real symbol, mergeable and dce-able"
    );
    assert_eq!(
        dest.get_function("host_only")
            .expect("the declaration is folded in")
            .get_linkage(),
        Linkage::External,
    );
}

#[test]
fn test_import_ir_as_available_externally_unterminated_buffer_is_a_parse_error() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");

    let r = import_ir_as_available_externally(&dest, &ctx, leaf_ir_unterminated(), "leaf");

    assert!(
        matches!(r, Err(ModuleLinkError::Parse(_))),
        "an unterminated buffer must be a typed Parse error, not an abort"
    );
    assert!(
        dest.get_function("leaf").is_none(),
        "a refused import must fold nothing"
    );
}

#[test]
fn test_import_ir_as_linkonce_odr_unterminated_buffer_is_a_parse_error() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");

    let r = import_ir_as_linkonce_odr(&dest, &ctx, leaf_ir_unterminated(), "leaf");

    assert!(matches!(r, Err(ModuleLinkError::Parse(_))));
}

#[test]
fn test_link_bitcode_module_unterminated_buffer_is_a_parse_error() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");

    // A plausible bitcode header with its terminator missing — the shape of a
    // `--emit=bitcode` file read back off disk.
    let r = link_bitcode_module(&dest, &ctx, b"BC\xc0\xde", "blob");

    assert!(
        matches!(r, Err(ModuleLinkError::Parse(_))),
        "an unterminated bitcode blob must be a typed Parse error, not an abort"
    );
}

#[test]
fn test_link_bitcode_module_empty_buffer_is_a_parse_error() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");

    // The degenerate case the inkwell constructor indexes out of bounds on.
    let r = link_bitcode_module(&dest, &ctx, b"", "blob");

    assert!(matches!(r, Err(ModuleLinkError::Parse(_))));
}

#[test]
fn test_link_bitcode_module_accepts_inkwell_written_bitcode() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");
    let source = ctx.create_module("source");
    let i64t = ctx.i64_type();
    let f = source.add_function("folded", i64t.fn_type(&[], false), None);
    let builder = ctx.create_builder();
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    builder
        .build_return(Some(&i64t.const_int(7, false)))
        .expect("ret 7");
    let blob = source.write_bitcode_to_memory();

    // The producer the back-end actually uses: its buffer keeps the trailing
    // NUL, so the guard must let it through unchanged.
    link_bitcode_module(&dest, &ctx, blob.as_slice(), "blob").expect("real bitcode must fold");

    assert!(
        dest.get_function("folded").is_some(),
        "the merged module must carry the source's definition"
    );
    assert_valid!(dest);
}

#[test]
fn test_link_bitcode_module_terminated_but_malformed_blob_is_a_parse_error() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");

    // NUL-terminated, so the guard passes it on: the refusal must come from
    // LLVM's parser. The guard must not be the only thing rejecting garbage.
    let r = link_bitcode_module(&dest, &ctx, b"definitely not bitcode\0", "blob");

    assert!(
        matches!(r, Err(ModuleLinkError::Parse(_))),
        "a well-terminated but unparseable blob is still a Parse error"
    );
}

#[test]
fn test_import_ir_malformed_text_is_a_parse_error() {
    let ctx = Context::create();
    let dest = ctx.create_module("dest");

    let r = import_ir_as_available_externally(&dest, &ctx, b"this is not llvm ir\0", "leaf");

    assert!(matches!(r, Err(ModuleLinkError::Parse(_))));
}
