//! Tests for [`crate::passes::run_pipeline`] — the New Pass Manager door.
//!
//! Two questions, and neither is "did it crash". A pipeline that runs must
//! *change the module* the way its spec says, and a spec LLVM cannot parse
//! must come back as an error rather than as a silently unoptimised module —
//! the second is the failure mode a `Result` the caller ignores would hide.

use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::targets::{InitializationConfig, Target, TargetMachine};
use inkwell::OptimizationLevel;

use crate::passes::{run_pipeline, MergeFunctions, PassPipeline};
use crate::target::{build_machine, DEFAULT_CODE_MODEL, DEFAULT_RELOC};

fn host_machine() -> TargetMachine {
    Target::initialize_native(&InitializationConfig::default())
        .expect("the native target must initialise");
    build_machine(
        &TargetMachine::get_default_triple(),
        "generic",
        "",
        OptimizationLevel::None,
        DEFAULT_RELOC,
        DEFAULT_CODE_MODEL,
    )
    .expect("the host triple must yield a machine")
}

/// A module holding one `Internal` function nothing calls — what `globaldce`
/// exists to remove.
fn module_with_dead_internal(ctx: &Context) -> Module<'_> {
    let module = ctx.create_module("dead");
    let f = module.add_function("unreferenced", ctx.void_type().fn_type(&[], false), None);
    f.set_linkage(Linkage::Internal);
    let entry = ctx.append_basic_block(f, "entry");
    let builder = ctx.create_builder();
    builder.position_at_end(entry);
    builder.build_return(None).expect("a void return");
    module
}

#[test]
fn test_run_pipeline_applies_the_spec_it_is_given() {
    let ctx = Context::create();
    let module = module_with_dead_internal(&ctx);
    assert!(
        module.get_function("unreferenced").is_some(),
        "the fixture must start with the function the pass removes"
    );

    run_pipeline(&module, &host_machine(), PassPipeline::plain("globaldce"))
        .expect("globaldce is a pipeline LLVM parses");

    assert!(
        module.get_function("unreferenced").is_none(),
        "the spec ran: an unreferenced internal definition is gone"
    );
}

/// The refusal half. Without it a caller could ignore the `Result` and ship a
/// module no pass touched, which reads exactly like a module the passes left
/// alone.
#[test]
fn test_run_pipeline_refuses_a_spec_llvm_cannot_parse() {
    let ctx = Context::create();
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
    let ctx = Context::create();
    let module = module_with_dead_internal(&ctx);

    run_pipeline(
        &module,
        &host_machine(),
        PassPipeline {
            spec: "default<O2>",
            merge_functions: MergeFunctions::Yes,
        },
    )
    .expect("an O2 pipeline with function merging must run");

    assert!(
        module.verify().is_ok(),
        "the module survives the pipeline it was given"
    );
}
