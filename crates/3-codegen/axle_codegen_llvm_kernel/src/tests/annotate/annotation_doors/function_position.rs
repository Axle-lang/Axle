//! Function-position attachment.

use crate::tests::annotate::annotation_doors::*;

/// The kinds the standing round trip does not list.
#[test]
fn test_apply_fn_attr_noinline_and_speculatable_reach_the_ir() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_inline");
    let outlined = two_ptr_declaration(&ctx, &module, "outlined");
    let pure = two_ptr_declaration(&ctx, &module, "pure");

    apply_fn_attr(ctx.types(), outlined, AttrKind::Noinline);
    apply_fn_attr(ctx.types(), pure, AttrKind::Speculatable);

    let ir = module.ir_text();
    assert!(ir.contains("noinline"), "{ir}");
    assert!(ir.contains("speculatable"), "{ir}");
}

/// The removal is aimed: the neighbouring attribute stays.
#[test]
fn test_remove_fn_attr_drops_only_the_named_kind() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_remove_one");
    let f = two_ptr_declaration(&ctx, &module, "f");
    apply_fn_attr(ctx.types(), f, AttrKind::Cold);
    apply_fn_attr(ctx.types(), f, AttrKind::Nounwind);

    remove_fn_attr(f, AttrKind::Cold);

    let ir = module.ir_text();
    assert!(ir.contains("nounwind"), "the other attribute stays:\n{ir}");
    assert!(!ir.contains("cold"), "the named attribute is gone:\n{ir}");
}

/// A function that never carried the kind is left exactly as it was.
#[test]
fn test_remove_fn_attr_of_an_absent_kind_changes_nothing() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_remove_absent");
    let f = two_ptr_declaration(&ctx, &module, "f");
    apply_fn_attr(ctx.types(), f, AttrKind::Nounwind);
    let before = module.ir_text();

    remove_fn_attr(f, AttrKind::Cold);

    assert_eq!(module.ir_text(), before);
}

#[test]
fn test_remove_fn_attr_then_apply_restores_the_attribute() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_remove_restore");
    let f = two_ptr_declaration(&ctx, &module, "f");
    apply_fn_attr(ctx.types(), f, AttrKind::Cold);
    remove_fn_attr(f, AttrKind::Cold);

    apply_fn_attr(ctx.types(), f, AttrKind::Cold);

    assert!(module.ir_text().contains("cold"));
}

/// The removal is on one function: a sibling carrying the same kind keeps it.
#[test]
fn test_remove_fn_attr_leaves_a_sibling_function_alone() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_remove_sibling");
    let first = two_ptr_declaration(&ctx, &module, "first");
    let second = two_ptr_declaration(&ctx, &module, "second");
    apply_fn_attr(ctx.types(), first, AttrKind::Cold);
    apply_fn_attr(ctx.types(), second, AttrKind::Cold);

    remove_fn_attr(first, AttrKind::Cold);

    let ir = module.ir_text();
    assert!(!declaration_line(&ir, "first").contains('#'), "{ir}");
    assert!(declaration_line(&ir, "second").contains('#'), "{ir}");
}

/// A second value for the same key replaces the first.
#[test]
fn test_apply_fn_string_replaces_the_value_of_an_existing_key() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_string_replace");
    let f = two_ptr_declaration(&ctx, &module, "f");

    apply_fn_string(ctx.types(), f, "probe-key", "one");
    apply_fn_string(ctx.types(), f, "probe-key", "two");

    let ir = module.ir_text();
    assert!(ir.contains("\"probe-key\"=\"two\""), "{ir}");
    assert!(!ir.contains("\"one\""), "{ir}");
}

#[test]
fn test_apply_fn_string_keeps_distinct_keys_side_by_side() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_string_keys");
    let f = two_ptr_declaration(&ctx, &module, "f");

    apply_fn_string(ctx.types(), f, "probe-first", "a");
    apply_fn_string(ctx.types(), f, "probe-second", "b");

    let ir = module.ir_text();
    assert!(ir.contains("\"probe-first\"=\"a\""), "{ir}");
    assert!(ir.contains("\"probe-second\"=\"b\""), "{ir}");
}

/// No count argument prints no second index, whichever argument holds the size.
#[test]
fn test_apply_fn_allocsize_without_a_count_prints_one_index() {
    for element in [0u32, 1] {
        let ctx = Context::new();
        let module = ctx.open_module("annotation_allocsize_single");
        let f = allocator_declaration(&ctx, &module, "alloc");

        apply_fn_allocsize(ctx.types(), f, element, None);

        let ir = module.ir_text();
        assert!(ir.contains(&format!("allocsize({element})")), "{ir}");
        assert!(!ir.contains(&format!("allocsize({element},")), "{ir}");
    }
}

/// A count at argument zero is a count, not the absence of one.
#[test]
fn test_apply_fn_allocsize_with_a_count_prints_both_indices() {
    for (element, count) in [(0u32, 0u32), (0, 1), (1, 1)] {
        let ctx = Context::new();
        let module = ctx.open_module("annotation_allocsize_pair");
        let f = allocator_declaration(&ctx, &module, "alloc");

        apply_fn_allocsize(ctx.types(), f, element, Some(count));

        let ir = module.ir_text();
        assert!(
            ir.contains(&format!("allocsize({element},{count})")),
            "{ir}"
        );
    }
}

/// `coldcc` is set on its own function and undone by the default, and a sibling
/// never sees it: a convention mismatch between a declaration and its calls is
/// undefined behaviour with no diagnostic.
#[test]
fn test_set_call_conv_applies_to_one_function_and_can_be_reset() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_conv");
    let tuned = two_ptr_declaration(&ctx, &module, "tuned");
    let plain = two_ptr_declaration(&ctx, &module, "plain");
    assert_eq!(tuned.call_convention(), C_CONVENTION);

    set_call_conv(tuned, COLDCC);

    let ir = module.ir_text();
    assert_eq!(tuned.call_convention(), COLDCC);
    assert!(declaration_line(&ir, "tuned").contains("coldcc"), "{ir}");
    assert!(!declaration_line(&ir, "plain").contains("coldcc"), "{ir}");
    assert_eq!(plain.call_convention(), C_CONVENTION);

    set_call_conv(tuned, C_CONVENTION);
    assert_eq!(tuned.call_convention(), C_CONVENTION);
    assert!(!declaration_line(&module.ir_text(), "tuned").contains("coldcc"));
}
