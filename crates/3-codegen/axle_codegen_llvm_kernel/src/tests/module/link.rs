//! Module folding — the entry points of [`crate::module::fold::link`].
//!
//! Every entry point refuses a buffer that does not end in a NUL byte, as a
//! typed [`ModuleLinkError::Parse`]: a blob that took a trip through the
//! filesystem, or a `build.rs` that forgot the terminator, is a build step
//! that half-ran, and the typed error says so before LLVM's parser reports
//! something about the bytes. An empty slice is refused the same way.
//!
//! The accept side matters just as much: the guard must not reject what the
//! real caller passes, so the bitcode path is exercised with inkwell's own
//! `write_bitcode_to_memory` output — the exact producer the back-end feeds
//! it — rather than a hand-typed byte string.

use axle_common::IntBits;

use crate::calls::{CallArgs, FnParams};
use crate::downcast::call_site_basic;
use crate::ir::Context;
use crate::module::fold::link::{
    import_ir_as_available_externally, import_ir_as_linkonce_odr, link_bitcode_module,
    ModuleLinkError, LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES,
};
use crate::module::{Linkage, Module};
use crate::widths::SignFill;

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
    let dest = ctx.open_module("dest");
    let i64t = ctx.types().int(IntBits::B64);
    let leaf = dest.declare_function("leaf", FnParams::new().and(i64t).fn_type(i64t), None);
    let caller = dest.declare_function("caller", FnParams::new().fn_type(i64t), None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let call = ir
        .call(
            leaf,
            &CallArgs::new().and(i64t.const_bits(1, SignFill::Zeroed)),
            "c",
        )
        .expect("a direct call to a declared function builds");
    let v = call_site_basic(call).expect("leaf returns i64, so the call yields a basic value");
    ir.ret(Some(v)).expect("ret builds");
    dest
}

/// `LEAF_IR` with its terminator chopped off — the shape a blob read back
/// from a file, or built by a producer that forgot the NUL, actually has.
fn leaf_ir_unterminated() -> &'static [u8] {
    &LEAF_IR[..LEAF_IR.len() - 1]
}

#[test]
fn test_import_ir_as_available_externally_retags_definitions_and_strips_tuning() {
    let ctx = Context::new();
    let dest = dest_calling_leaf(&ctx);

    import_ir_as_available_externally(&dest, &ctx, LEAF_IR, "leaf")
        .expect("a NUL-terminated, well-formed leaf must fold");

    let leaf = dest.function("leaf").expect("the definition is folded in");
    assert_eq!(
        leaf.linkage(),
        Linkage::AvailableExternally,
        "the real body lives in the staticlib; this copy exists to be inlined"
    );
    let decl = dest
        .function("host_only")
        .expect("the declaration is folded in");
    assert_eq!(
        decl.linkage(),
        Linkage::External,
        "a declaration must stay external or the linker stops resolving it"
    );
    for key in [LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES] {
        assert!(
            !leaf.text().contains(key),
            "{key} must be stripped or the inliner refuses on a feature-subset \
             check; IR was:\n{}",
            dest.ir_text()
        );
    }
}

#[test]
fn test_import_ir_as_linkonce_odr_retags_definitions() {
    let ctx = Context::new();
    let dest = dest_calling_leaf(&ctx);

    import_ir_as_linkonce_odr(&dest, &ctx, LEAF_IR, "leaf")
        .expect("a NUL-terminated, well-formed leaf must fold");

    let leaf = dest.function("leaf").expect("the definition is folded in");
    assert_eq!(
        leaf.linkage(),
        Linkage::LinkOnceOdr,
        "this leaf must be emitted as a real symbol, mergeable and dce-able"
    );
    assert_eq!(
        dest.function("host_only")
            .expect("the declaration is folded in")
            .linkage(),
        Linkage::External,
    );
}

#[test]
fn test_import_ir_as_available_externally_unterminated_buffer_is_a_parse_error() {
    let ctx = Context::new();
    let dest = ctx.open_module("dest");

    let r = import_ir_as_available_externally(&dest, &ctx, leaf_ir_unterminated(), "leaf");

    assert!(
        matches!(r, Err(ModuleLinkError::Parse(_))),
        "an unterminated buffer must be a typed Parse error, not an abort"
    );
    assert!(
        dest.function("leaf").is_none(),
        "a refused import must fold nothing"
    );
}

#[test]
fn test_import_ir_as_linkonce_odr_unterminated_buffer_is_a_parse_error() {
    let ctx = Context::new();
    let dest = ctx.open_module("dest");

    let r = import_ir_as_linkonce_odr(&dest, &ctx, leaf_ir_unterminated(), "leaf");

    assert!(matches!(r, Err(ModuleLinkError::Parse(_))));
}

#[test]
fn test_link_bitcode_module_unterminated_buffer_is_a_parse_error() {
    let ctx = Context::new();
    let dest = ctx.open_module("dest");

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
    let ctx = Context::new();
    let dest = ctx.open_module("dest");

    // The degenerate case the inkwell constructor indexes out of bounds on.
    let r = link_bitcode_module(&dest, &ctx, b"", "blob");

    assert!(matches!(r, Err(ModuleLinkError::Parse(_))));
}

#[test]
fn test_link_bitcode_module_accepts_inkwell_written_bitcode() {
    let ctx = Context::new();
    let dest = ctx.open_module("dest");
    let source = ctx.open_module("source");
    let i64t = ctx.types().int(IntBits::B64);
    let f = source.declare_function("folded", FnParams::new().fn_type(i64t), None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(Some(i64t.const_bits(7, SignFill::Zeroed).into()))
        .expect("ret 7");
    let blob = source.bitcode();

    // The producer the back-end actually uses: its buffer keeps the trailing
    // NUL, so the guard must let it through unchanged.
    link_bitcode_module(&dest, &ctx, blob.as_slice(), "blob").expect("real bitcode must fold");

    assert!(
        dest.function("folded").is_some(),
        "the merged module must carry the source's definition"
    );
    assert_valid!(dest);
}

#[test]
fn test_link_bitcode_module_terminated_but_malformed_blob_is_a_parse_error() {
    let ctx = Context::new();
    let dest = ctx.open_module("dest");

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
    let ctx = Context::new();
    let dest = ctx.open_module("dest");

    let r = import_ir_as_available_externally(&dest, &ctx, b"this is not llvm ir\0", "leaf");

    assert!(matches!(r, Err(ModuleLinkError::Parse(_))));
}

/// The stripped attributes must be gone from the module, not merely from the one
/// function's own text: the attribute group a function points at is printed beside
/// the module, so the check reads the module text.
#[test]
fn test_import_ir_as_available_externally_strips_host_tuning_from_the_module() {
    let ctx = Context::new();
    let dest = dest_calling_leaf(&ctx);

    import_ir_as_available_externally(&dest, &ctx, LEAF_IR, "leaf")
        .expect("a NUL-terminated, well-formed leaf must fold");

    let text = dest.ir_text();
    for key in [LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES] {
        assert!(
            !text.contains(key),
            "{key} must be stripped from every attribute group or the inliner refuses:\n{text}"
        );
    }
}

/// The linkonce import strips the same host tuning, read from the module text for
/// the same reason as the available-externally import.
#[test]
fn test_import_ir_as_linkonce_odr_strips_host_tuning_from_the_module() {
    let ctx = Context::new();
    let dest = dest_calling_leaf(&ctx);

    import_ir_as_linkonce_odr(&dest, &ctx, LEAF_IR, "leaf")
        .expect("a NUL-terminated, well-formed leaf must fold");

    let text = dest.ir_text();
    for key in [LL_ATTR_TARGET_CPU, LL_ATTR_TARGET_FEATURES] {
        assert!(
            !text.contains(key),
            "{key} must be stripped from every attribute group:\n{text}"
        );
    }
}

/// Two strong definitions of one external symbol cannot both survive a link: LLVM
/// refuses the second, and the refusal reaches the caller as a link error.
#[test]
fn test_link_bitcode_module_refuses_a_second_definition_of_a_symbol() {
    let ctx = Context::new();
    let i64t = ctx.types().int(IntBits::B64);
    let dest = ctx.open_module("dest");
    let existing = dest.declare_function("folded", FnParams::new().fn_type(i64t), None);
    let dest_builder = ctx.open_builder();
    let dest_ir = dest_builder.ir();
    dest_ir.position(dest_ir.append_in(existing, "entry"));
    dest_ir
        .ret(Some(i64t.const_bits(1, SignFill::Zeroed).into()))
        .expect("ret 1");

    let source = ctx.open_module("source");
    let incoming = source.declare_function("folded", FnParams::new().fn_type(i64t), None);
    let source_builder = ctx.open_builder();
    let source_ir = source_builder.ir();
    source_ir.position(source_ir.append_in(incoming, "entry"));
    source_ir
        .ret(Some(i64t.const_bits(2, SignFill::Zeroed).into()))
        .expect("ret 2");
    let blob = source.bitcode();

    let refusal = link_bitcode_module(&dest, &ctx, blob.as_slice(), "blob").err();

    assert!(
        matches!(refusal, Some(ModuleLinkError::Link(_))),
        "a symbol defined twice must be a link refusal, got {refusal:?}"
    );
}
