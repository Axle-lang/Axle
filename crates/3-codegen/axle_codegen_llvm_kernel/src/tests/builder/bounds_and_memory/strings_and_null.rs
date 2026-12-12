//! Strings and null tests.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_global_string_ptr_defines_a_nul_terminated_content_addressed_constant() {
    const INTERNED_BYTES: &str = r#"c"hi\00""#;
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let global = fb.global_string_ptr("hi", "msg").expect("a global");
    fb.ret(Some(i64_param(f).into())).expect("ret builds");

    assert!(
        module.global("msg").is_some(),
        "the global carries the name given"
    );
    let ir = module.ir_text();
    let line = ir
        .lines()
        .find(|line| line.starts_with("@msg ="))
        .expect("the global is printed");
    for expected in ["private", "unnamed_addr", "constant", INTERNED_BYTES] {
        assert!(line.contains(expected), "`{expected}` missing from: {line}");
    }
    assert_eq!(
        global.address(),
        module.global("msg").expect("named").address()
    );
}

#[test]
fn test_is_null_and_is_not_null_emit_the_two_opposite_compares() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let slot = fb
        .alloca_in_entry(ctx.types().int(IntBits::B64), "s")
        .expect("an entry slot");

    let null_test = fb.is_null(slot, "n").expect("compare builds");
    let present_test = fb.is_not_null(slot, "nn").expect("compare builds");

    let null_text = null_test
        .as_int()
        .instruction()
        .expect("a compare against a runtime address is an instruction")
        .text();
    let present_text = present_test
        .as_int()
        .instruction()
        .expect("a compare against a runtime address is an instruction")
        .text();
    assert!(null_text.contains("icmp eq ptr %s, null"), "{null_text}");
    assert!(
        present_text.contains("icmp ne ptr %s, null"),
        "{present_text}"
    );
}

#[test]
fn test_null_tests_of_the_null_constant_fold_to_the_matching_constant() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let null = fb.const_null();

    let is_null = fb.is_null(null, "n").expect("compare builds");
    let is_not_null = fb.is_not_null(null, "nn").expect("compare builds");

    assert!(is_null.is_const_true(), "null is null");
    assert!(is_not_null.is_const_false(), "null is not non-null");
}
