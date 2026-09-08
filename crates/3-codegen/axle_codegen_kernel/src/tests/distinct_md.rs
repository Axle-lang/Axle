//! [`MdNode::distinct_self_referential`] — identity that survives LLVM's
//! metadata uniquing.
//!
//! The property that matters is not how the node prints; it is that two
//! nodes built from *equal* properties are two different nodes. That is the
//! whole reason the shape exists, and it is the assertion an ordinary
//! [`md_node`](crate::metadata::md_node) fails.

use inkwell::context::Context;
use inkwell::values::MetadataValue;

use crate::metadata::{kind_id, md_node, md_string, set_metadata, MdNode};

/// Build a two-block function whose branch carries `node` under the
/// `llvm.loop` kind — the production shape — and return the printed module.
fn attach_to_a_branch_and_print<'ctx>(ctx: &'ctx Context, node: MdNode<'ctx>) -> String {
    // The module name must not contain "distinct": one test asserts the
    // keyword's absence, and a polluting name would always match.
    let module = ctx.create_module("md_identity");
    let builder = ctx.create_builder();
    let f = module.add_function("loop_fn", ctx.void_type().fn_type(&[], false), None);
    let entry = ctx.append_basic_block(f, "entry");
    let body = ctx.append_basic_block(f, "body");
    builder.position_at_end(entry);
    let br = builder
        .build_unconditional_branch(body)
        .expect("an unconditional branch");
    builder.position_at_end(body);
    builder.build_return(None).expect("ret");
    set_metadata(br, kind_id(ctx, "llvm.loop"), node).expect("attach on a branch");
    assert!(
        module.verify().is_ok(),
        "a module carrying the node must verify:\n{}",
        module.print_to_string().to_string()
    );
    module.print_to_string().to_string()
}

/// Two nodes with **identical** properties are two distinct nodes. LLVM
/// uniques structurally-equal tuples, so this is exactly what an ordinary
/// `md_node` cannot deliver — and what `!llvm.loop` needs to tell two loops
/// apart.
#[test]
fn test_distinct_self_referential_gives_equal_properties_two_identities() {
    let ctx = Context::create();
    let props = [md_string(&ctx, "llvm.loop.unroll.disable").into()];

    let a = MdNode::distinct_self_referential(&ctx, &props).expect("a node is built");
    let b = MdNode::distinct_self_referential(&ctx, &props).expect("a node is built");
    assert_ne!(
        a, b,
        "two distinct nodes must not be uniqued into one identity"
    );

    // The contrast that makes the claim mean something: the same properties
    // through the uniquing constructor *do* collapse.
    let uniqued_a = md_node(&ctx, &props);
    let uniqued_b = md_node(&ctx, &props);
    assert_eq!(
        uniqued_a, uniqued_b,
        "test premise: md_node uniques equal tuples, which is why the \
         distinct form exists"
    );
}

/// The node prints in LLVM's canonical `distinct !{…}` form, so the
/// identity-keyed consumers recognise it.
#[test]
fn test_distinct_self_referential_prints_the_distinct_form() {
    let ctx = Context::create();
    let node = MdNode::distinct_self_referential(&ctx, &[md_string(&ctx, "axle.probe").into()])
        .expect("a node is built");
    let ir = attach_to_a_branch_and_print(&ctx, node);
    assert!(
        ir.contains("distinct !{"),
        "the node must print as distinct; got:\n{ir}"
    );
}

/// The caller's properties survive the identity rewrite: the placeholder
/// occupies slot 0 and only slot 0, so property one is still property one.
#[test]
fn test_distinct_self_referential_keeps_every_caller_property() {
    let ctx = Context::create();
    let node = MdNode::distinct_self_referential(
        &ctx,
        &[
            md_string(&ctx, "axle.first").into(),
            md_string(&ctx, "axle.second").into(),
        ],
    )
    .expect("a node is built");

    let operands = node
        .into_raw()
        .get_node_values()
        .expect("the result is a node");
    assert_eq!(
        operands.len(),
        3,
        "the identity slot is added to the caller's properties, not in place of one"
    );
    match operands.first().expect("slot 0 exists") {
        inkwell::values::BasicMetadataValueEnum::MetadataValue(slot0) => assert_eq!(
            *slot0,
            node.into_raw(),
            "slot 0 must be the node itself — that is what pins the identity"
        ),
        other => panic!("slot 0 must hold the self-reference, got {other:?}"),
    }

    let ir = attach_to_a_branch_and_print(&ctx, node);
    for property in ["axle.first", "axle.second"] {
        assert!(
            ir.contains(property),
            "{property} must survive the identity rewrite; got:\n{ir}"
        );
    }
}

/// Degenerate input: no properties at all. The identity slot alone is a
/// valid node — a bare marker whose only content is *being itself* — so the
/// call succeeds and still yields a distinct node.
#[test]
fn test_distinct_self_referential_with_no_properties_is_still_distinct() {
    let ctx = Context::create();
    let a = MdNode::distinct_self_referential(&ctx, &[]).expect("an identity-only node");
    let b = MdNode::distinct_self_referential(&ctx, &[]).expect("an identity-only node");
    assert_ne!(a, b, "identity-only nodes are still two identities");

    let operands: Vec<MetadataValue<'_>> = a
        .into_raw()
        .get_node_values()
        .expect("the result is a node")
        .into_iter()
        .filter_map(|op| match op {
            inkwell::values::BasicMetadataValueEnum::MetadataValue(v) => Some(v),
            _ => None,
        })
        .collect();
    assert_eq!(operands.len(), 1, "only the identity slot is present");

    let ir = attach_to_a_branch_and_print(&ctx, a);
    assert!(
        ir.contains("distinct !{"),
        "an identity-only node must still print as distinct; got:\n{ir}"
    );
}
