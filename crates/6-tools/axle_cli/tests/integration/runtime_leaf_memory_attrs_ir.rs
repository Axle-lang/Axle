//! IR-text guard: the string recycler's release, reached through the folded
//! `axle_string_free` leaf, keeps the `memory(…)` summary the runtime catalogue
//! gives it.
//!
//! The folded leaf arrives with rustc's bare declaration of the release. Without
//! the catalogue's summary LLVM reads the call as a clobber of every global, so
//! the process-wide hash key — written once at program start — is reloaded after
//! each owned-string drop instead of staying in a register.

use axle_codegen::OptLevel;

use super::support::{attribute_group, emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/strings/hash_seed_not_reloaded_across_free.axle";

const POOL_FREE: &str = "axle_string_pool_free";

/// The release's declaration at `level`, with the attribute group it names.
fn pool_free_group(level: OptLevel) -> String {
    let ir = emit_ir(&workspace_root().join(SAMPLE), level)
        .unwrap_or_else(|e| panic!("emit of {SAMPLE} at {level:?}: {e}"));
    let declaration = ir
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("declare") && l.contains(&format!("@{POOL_FREE}(")))
        .unwrap_or_else(|| {
            panic!(
                "the fold must leave a `declare` of @{POOL_FREE} at {level:?}:
{ir}"
            )
        });
    format!("{declaration} {}", attribute_group(&ir, declaration))
}

/// The release is bounded to its argument and the recycler's state, and may
/// free — at every level the optimiser runs.
#[test]
fn test_string_pool_free_declaration_is_bounded_and_may_free() {
    for level in [OptLevel::O2, OptLevel::O3] {
        let group = pool_free_group(level);
        assert!(
            group.contains("memory(argmem: readwrite, inaccessiblemem: readwrite)"),
            "the release must not read as a clobber of every global at {level:?}:
{group}"
        );
        assert!(
            !group.contains("nofree"),
            "the release hands blocks back to the allocator, so it may free:
{group}"
        );
    }
}
