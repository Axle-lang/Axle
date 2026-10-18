//! IR-text guard: the block-cache calls the native-leaf fold leaves behind
//! `axle_shared_alloc` keep the attributes the runtime catalogue gives them.

use axle_codegen::OptLevel;

use super::support::{attribute_group, emit_ir, function_body, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/optimize/shared_alloc_alias_across_iterations.axle";

const CACHE_ALLOC: &str = "axle_shared_cache_alloc";
const CACHE_FREE: &str = "axle_shared_cache_free";

fn optimised() -> String {
    emit_ir(&workspace_root().join(SAMPLE), OptLevel::O3)
        .unwrap_or_else(|e| panic!("O3 emit of {SAMPLE}: {e}"))
}

/// The cache allocator's declaration carries the row's return `noalias`.
#[test]
fn test_folded_cache_alloc_declaration_keeps_the_catalogue_noalias() {
    let ir = optimised();
    let declaration = ir
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("declare") && l.contains(&format!("@{CACHE_ALLOC}(")))
        .unwrap_or_else(|| panic!("the fold must leave a `declare` of @{CACHE_ALLOC}:\n{ir}"));
    assert!(
        declaration.contains("noalias"),
        "the cache allocator must be declared `noalias`:\n{declaration}"
    );
}

/// The cache's free is bounded to its arguments and the cache's state, and may
/// free.
#[test]
fn test_folded_cache_free_declaration_is_bounded_and_may_free() {
    let ir = optimised();
    let declaration = ir
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("declare") && l.contains(&format!("@{CACHE_FREE}(")))
        .unwrap_or_else(|| {
            panic!(
                "the fold must leave a `declare` of @{CACHE_FREE}:
{ir}"
            )
        });
    let group = attribute_group(&ir, declaration);
    assert!(
        group.contains("memory(argmem: readwrite, inaccessiblemem: readwrite)"),
        "the free is bounded to its arguments and the cache's state:
{group}"
    );
    assert!(
        !group.contains("nofree"),
        "a full class goes back to the allocator, so the free may free:
{group}"
    );
}

/// An unpublished block's header is plain stores.
///
/// The probe is the body of `run`, the function that allocates in a loop, so it
/// measures something only while the folded leaf — and with it the header write
/// — has been inlined there. The positive half says so: without it, a build that
/// left the allocation in a callee would satisfy the absence below by never
/// looking at the stores at all.
#[test]
fn test_fresh_shared_block_header_is_written_without_atomic_stores() {
    let ir = optimised();
    let body = function_body(&ir, "run");
    assert!(
        body.contains(&format!("@{CACHE_ALLOC}(")),
        "`run` must hold the folded allocator, or the absence below measures \
         nothing — re-target this guard at whichever body inlines it:\n{body}"
    );
    assert!(
        !body.contains("store atomic"),
        "the header of an unpublished block is plain stores:\n{body}"
    );
}
