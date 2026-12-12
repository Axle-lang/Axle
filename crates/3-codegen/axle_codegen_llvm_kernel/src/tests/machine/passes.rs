//! Tests for [`crate::machine::passes::run_pipeline`] — the New Pass Manager door.
//!
//! Two questions, and neither is "did it crash". A pipeline that runs must
//! *change the module* the way its spec says, and a spec LLVM cannot parse
//! must come back as an error rather than as a silently unoptimised module —
//! the second is the failure mode a `Result` the caller ignores would hide.

use crate::calls::FnParams;
use crate::ir::Context;
use crate::machine::passes::{run_pipeline, MergeFunctions, PassPipeline};
use crate::machine::{build_machine, host_triple, Machine, OptLevel, DEFAULT_RELOC};
use crate::module::{Linkage, Module};

fn host_machine() -> Machine {
    build_machine(host_triple(), "generic", "", OptLevel::None, DEFAULT_RELOC)
        .expect("the host triple must yield a machine")
}

/// A module holding one `Internal` function nothing calls — what `globaldce`
/// exists to remove.
fn module_with_dead_internal(ctx: &Context) -> Module<'_> {
    let module = ctx.open_module("dead");
    let signature = FnParams::new().fn_type_void(ctx.types());
    let f = module.declare_function("unreferenced", signature, None);
    f.set_linkage(Linkage::Internal);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("a void return");
    module
}

#[test]
fn test_run_pipeline_applies_the_spec_it_is_given() {
    let ctx = Context::new();
    let module = module_with_dead_internal(&ctx);
    assert!(
        module.function("unreferenced").is_some(),
        "the fixture must start with the function the pass removes"
    );

    run_pipeline(&module, &host_machine(), PassPipeline::plain("globaldce"))
        .expect("globaldce is a pipeline LLVM parses");

    assert!(
        module.function("unreferenced").is_none(),
        "the spec ran: an unreferenced internal definition is gone"
    );
}

/// The refusal half. Without it a caller could ignore the `Result` and ship a
/// module no pass touched, which reads exactly like a module the passes left
/// alone.
#[test]
fn test_run_pipeline_refuses_a_spec_llvm_cannot_parse() {
    let ctx = Context::new();
    let module = module_with_dead_internal(&ctx);

    let err = run_pipeline(
        &module,
        &host_machine(),
        PassPipeline::plain("not-a-pass-name"),
    )
    .expect_err("an unparseable spec must not pass silently");

    assert!(
        format!("{err:?}").contains("run_pipeline"),
        "the refusal names the operation that refused: {err:?}"
    );
}

/// The option travels with the spec, so a caller states the whole request.
/// Asserted through the run rather than by reading the option back: inkwell
/// exposes no getter, and what matters is that the flag reaches LLVM.
#[test]
fn test_merge_functions_rides_the_same_request() {
    let ctx = Context::new();
    let module = module_with_dead_internal(&ctx);

    run_pipeline(
        &module,
        &host_machine(),
        PassPipeline {
            spec: "default<O2>",
            tail: None,
            merge_functions: MergeFunctions::Yes,
        },
    )
    .expect("an O2 pipeline with function merging must run");

    assert!(
        module.verify().is_ok(),
        "the module survives the pipeline it was given"
    );
}

/// The tail is part of the same request: a spec that leaves the dead function
/// alone followed by a tail that removes it must end with it gone.
#[test]
fn test_run_pipeline_runs_the_tail_after_the_spec() {
    let ctx = Context::new();
    let module = module_with_dead_internal(&ctx);

    run_pipeline(
        &module,
        &host_machine(),
        PassPipeline {
            tail: Some("globaldce"),
            ..PassPipeline::plain("function(simplifycfg)")
        },
    )
    .expect("a spec followed by a tail is one pipeline");

    assert!(
        module.function("unreferenced").is_none(),
        "the tail ran: the spec alone never removes a function"
    );
}

/// A tail LLVM cannot parse is refused like a bad spec, not skipped.
#[test]
fn test_run_pipeline_refuses_a_tail_llvm_cannot_parse() {
    let ctx = Context::new();
    let module = module_with_dead_internal(&ctx);

    run_pipeline(
        &module,
        &host_machine(),
        PassPipeline {
            tail: Some("not-a-pass-name"),
            ..PassPipeline::plain("globaldce")
        },
    )
    .expect_err("an unparseable tail must not pass silently");
}

/// An external definition is part of the module's interface: nothing in the module
/// calls it, and dead-function elimination must still keep it.
#[test]
fn test_run_pipeline_keeps_an_external_definition_under_globaldce() {
    let ctx = Context::new();
    let module = ctx.open_module("public");
    let signature = FnParams::new().fn_type_void(ctx.types());
    let public = module.declare_function("public_entry", signature, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(public, "entry"));
    ir.ret(None).expect("a void return");

    run_pipeline(&module, &host_machine(), PassPipeline::plain("globaldce"))
        .expect("globaldce is a pipeline LLVM parses");

    assert!(
        module.function("public_entry").is_some(),
        "an external definition is not dead code, whatever nothing in the module calls"
    );
}

/// A refused spec runs nothing: the dead function the spec would have removed is
/// still present, and the module still verifies.
#[test]
fn test_run_pipeline_refusal_leaves_the_dead_function_in_place() {
    let ctx = Context::new();
    let module = module_with_dead_internal(&ctx);

    let refusal = run_pipeline(
        &module,
        &host_machine(),
        PassPipeline::plain("not-a-pass-name"),
    )
    .err();

    assert!(refusal.is_some(), "the unparseable spec is refused");
    assert!(
        module.function("unreferenced").is_some(),
        "a refused pipeline must not have run any pass"
    );
    assert!(
        module.verify().is_ok(),
        "the module is untouched by the refusal:\n{}",
        module.ir_text()
    );
}

/// A plain request leaves every option at LLVM's default: no tail, and no function
/// merging, which is a choice a caller has to state.
#[test]
fn test_pipeline_plain_leaves_every_option_at_its_default() {
    let pipeline = PassPipeline::plain("default<O2>");

    assert_eq!(pipeline.spec, "default<O2>");
    assert_eq!(pipeline.tail, None);
    assert_eq!(pipeline.merge_functions, MergeFunctions::No);
}
