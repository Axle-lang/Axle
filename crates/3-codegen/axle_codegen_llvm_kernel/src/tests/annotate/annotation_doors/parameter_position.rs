//! Parameter- and return-position attachment.

use crate::tests::annotate::annotation_doors::*;

/// Each attribute lands on the index it was given, and no other.
#[test]
fn test_apply_param_attr_keeps_two_parameters_apart() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_param_attr");
    let f = two_ptr_definition(&ctx, &module, "f");

    apply_param_attr(ctx.types(), f, AttrKind::Noalias, 0);
    apply_param_attr(ctx.types(), f, AttrKind::Nonnull, 1);

    let ir = module.ir_text();
    assert!(ir.contains("noalias %0"), "{ir}");
    assert!(ir.contains("nonnull %1"), "{ir}");
    assert!(!ir.contains("noalias %1"), "{ir}");
    assert!(!ir.contains("nonnull %0"), "{ir}");
}

#[test]
fn test_apply_param_dereferenceable_lands_on_the_requested_parameter() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_param_deref");
    let f = two_ptr_definition(&ctx, &module, "f");

    apply_param_dereferenceable(ctx.types(), f, DEREFERENCEABLE_BYTES, 1);

    let ir = module.ir_text();
    assert!(
        ir.contains(&format!("dereferenceable({DEREFERENCEABLE_BYTES}) %1")),
        "{ir}"
    );
    assert!(
        !ir.contains(&format!("dereferenceable({DEREFERENCEABLE_BYTES}) %0")),
        "{ir}"
    );
}

/// The byte count is a `u64` end to end: a count past 32 bits that printed
/// truncated would state a smaller allocation than the one proven.
#[test]
fn test_apply_param_dereferenceable_prints_counts_across_the_u64_range() {
    for bytes in [1, DEREFERENCEABLE_BYTES, BEYOND_U32] {
        let ctx = Context::new();
        let module = ctx.open_module("annotation_param_deref_range");
        let f = two_ptr_definition(&ctx, &module, "f");

        apply_param_dereferenceable(ctx.types(), f, bytes, 0);

        let ir = module.ir_text();
        assert!(ir.contains(&format!("dereferenceable({bytes})")), "{ir}");
    }
}

/// The alignment is a parameter's, not the return slot's.
#[test]
fn test_apply_param_align_stays_off_the_return_slot() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_param_align");
    let f = pointer_identity(&ctx, &module, "f");
    let claim = ProvenAlignment::claim(CLAIMED_ALIGN).expect("8 is representable");

    apply_param_align(ctx.types(), f, claim, 0);

    let ir = module.ir_text();
    assert!(ir.contains(&format!("align {CLAIMED_ALIGN} %0")), "{ir}");
    assert!(!ir.contains(&format!("align {CLAIMED_ALIGN} ptr")), "{ir}");
}

#[test]
fn test_apply_return_attr_stays_off_the_parameters() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_return_attr");
    let f = pointer_declaration(&ctx, &module, "g");

    apply_return_attr(ctx.types(), f, AttrKind::Noalias);

    let ir = module.ir_text();
    assert!(ir.contains("declare noalias ptr @g(ptr)"), "{ir}");
}

#[test]
fn test_apply_return_align_states_the_claim_on_the_return_slot() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_return_align");
    let f = pointer_declaration(&ctx, &module, "g");
    let claim = ProvenAlignment::claim(CLAIMED_ALIGN).expect("8 is representable");

    apply_return_align(ctx.types(), f, claim);

    let ir = module.ir_text();
    assert!(
        ir.contains(&format!("declare align {CLAIMED_ALIGN} ptr @g(ptr)")),
        "{ir}"
    );
}

/// A proof wider than any allocator hands back is stated at the ceiling.
#[test]
fn test_apply_return_align_caps_a_proof_past_the_ceiling() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_return_align_cap");
    let f = pointer_declaration(&ctx, &module, "g");
    let claim = ProvenAlignment::claim(64).expect("64 is representable");

    apply_return_align(ctx.types(), f, claim);

    let ir = module.ir_text();
    assert!(ir.contains("declare align 16 ptr @g(ptr)"), "{ir}");
}

#[test]
fn test_apply_return_dereferenceable_states_the_count_on_the_return_slot() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_return_deref");
    let f = pointer_declaration(&ctx, &module, "g");

    apply_return_dereferenceable(ctx.types(), f, DEREFERENCEABLE_BYTES);

    let ir = module.ir_text();
    assert!(
        ir.contains(&format!(
            "declare dereferenceable({DEREFERENCEABLE_BYTES}) ptr @g(ptr)"
        )),
        "{ir}"
    );
}
